import Foundation
import CryptoKit
import Observation
import RexyClient

/// The host owns the selection and approval. The provider only names numbered
/// targets and proposed values. Neither a pause nor a disconnect repeats a write.
@MainActor @Observable
final class WindowControlRequest {
    let workspace: Workspace
    let session: String
    let prompt: Prompt
    let items: [WindowInspection.Item]
    let surface: UUID
    let deadline = ContinuousClock.now.advanced(by: .seconds(60))
    private(set) var proposal: EventPage.WindowPlan?
    var receivedMessage = false
    var completed = 0
    var running = false
    var paused = false
    var inFlight = false
    @ObservationIgnored var task: Task<Void, Never>?
    @ObservationIgnored var expiry: Task<Void, Never>?
    @ObservationIgnored var fingerprints: [UUID: SHA256.Digest] = [:]

    init(workspace: Workspace, session: String, prompt: Prompt, items: [WindowInspection.Item], surface: UUID) {
        self.workspace = workspace
        self.session = session
        self.prompt = prompt
        self.items = items
        self.surface = surface
    }

    func review(_ plan: EventPage.WindowPlan) -> Bool {
        guard plan.message == prompt.id, !plan.action.isEmpty, (1...items.count).contains(plan.steps.count),
              Set(plan.steps.map(\.target)).count == plan.steps.count,
              plan.steps.allSatisfy({ (1...items.count).contains($0.target) && items[$0.target - 1].accepts($0.value) })
        else { return false }
        if let proposal { return plan == proposal }
        proposal = plan
        return true
    }

    func description(_ step: EventPage.WindowPlan.Step) -> String {
        switch items[step.target - 1].role {
        case .checkbox: return "Turn checkbox \(step.target) \(step.value)"
        case .scroll: return "Scroll to \(step.value)% (target \(step.target))"
        case .text:
            return step.value.isEmpty ? "Clear field \(step.target)" : "Replace field \(step.target) with “\(step.value)”"
        }
    }

    var status: String {
        guard let proposal else { return "Waiting for Rexy…" }
        if paused && inFlight { return "Pausing after this step…" }
        if paused { return "Paused · \(completed) of \(proposal.steps.count) verified" }
        if running { return "Step \(completed + 1) of \(proposal.steps.count)" }
        return proposal.steps.count == 1 ? "Review change" : "Review \(proposal.steps.count) changes"
    }

    func send(_ step: Workspace.ControlReply) async -> Workspace.ControlReceipt? {
        try? await workspace.control(step, in: session, message: prompt.id, action: proposal?.action, index: completed)
    }

    func cancel() {
        expiry?.cancel()
        task?.cancel()
        task = nil
        Task { _ = await send(.cancel) }
    }
}

extension MacWindowModel {
    func begin(_ request: WindowControlRequest) {
        control = request
        request.expiry = Task { [weak self, weak request] in
            guard let request else { return }
            do { try await Task.sleep(until: request.deadline, clock: .continuous) } catch { return }
            guard self?.control === request else { return }
            self?.resume()
            self?.issue = "Request expired. \(request.completed) verified. Check the window before starting again."
        }
    }

    func receiveControl(_ page: EventPage, session: String) {
        guard let request = control, session == request.session else { return }
        if page.paused == true { resume(); return }
        guard !request.inFlight else { return }
        // Earlier pages may still be replaying when the user asks for control.
        for event in page.events {
            if event.kind == "user" && event.messageId == request.prompt.id {
                request.receivedMessage = true
            } else if request.receivedMessage && ["assistant", "suspended", "user"].contains(event.kind) {
                resume()
                return
            }
        }
        guard !page.more else { return }
        if let plan = page.windowPlan, request.review(plan) { return }
        if request.proposal != nil || page.windowPlan != nil {
            resume()
            issue = "The request ended. Inspect again before requesting a change."
        }
    }

    func pauseControl() {
        guard let request = control, request.running else { return }
        request.paused = true
        if !request.inFlight {
            request.task?.cancel()
            request.task = nil
        }
    }

    func approveControls() {
        guard let request = control, request.task == nil, !request.inFlight, let proposal = request.proposal,
              let source, let geometry, request.surface == surfaceID,
              request.items.map(\.id) == selectedItems.map(\.id),
              observation?.generation == source.generation else { return }
        request.running = true
        request.paused = false
        request.task = Task { [weak self] in
            while !Task.isCancelled, self?.control === request, !request.paused {
                let step = proposal.steps[request.completed]
                let item = request.items[step.target - 1]
                request.inFlight = true
                let start = ContinuousClock.now
                let claim = await request.send(.claim)
                guard !Task.isCancelled, self?.control === request else { return }
                guard claim?.active == true, claim?.action == proposal.action, claim?.index == request.completed,
                      let remaining = claim?.remaining, remaining > 0 else {
                    request.inFlight = false
                    self?.resume()
                    self?.issue = "Approval expired. \(request.completed) verified. Inspect again."
                    return
                }
                let deadline = min(request.deadline, start.advanced(by: .milliseconds(remaining)))
                // Resume always goes through a fresh AX lookup and baseline check.
                let result = await MacControl.apply(item, value: step.value, originalText: request.fingerprints[item.id],
                                                    source: source, geometry: geometry, until: deadline)
                guard !Task.isCancelled, self?.control === request else { return }
                let receipt = await request.send(result)
                guard !Task.isCancelled, self?.control === request else { return }
                request.inFlight = false
                guard result == .verified, receipt?.active == true else {
                    self?.resume()
                    self?.issue = result == .stale
                        ? "Target changed. \(request.completed) verified. Inspect again to continue."
                        : "Step \(request.completed + 1) unconfirmed. Check the original window before continuing."
                    return
                }
                request.completed += 1
                if request.completed == proposal.steps.count {
                    request.expiry?.cancel()
                    request.task = nil
                    self?.control = nil
                    self?.resume()
                    self?.controlResult = request.completed == 1 ? "Change verified" : "\(request.completed) changes verified"
                    return
                }
                if request.paused { request.task = nil; return }
                // Give the user a visible pause point before the next write.
                do { try await Task.sleep(for: .seconds(1.5)) } catch { return }
            }
        }
    }
}
