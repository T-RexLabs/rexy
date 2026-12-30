import Foundation
import Observation
import RexyClient

/// A one-shot local grant. The closure of a tab, session or capture cancels
/// the task synchronously, before any asynchronous server cleanup.
@MainActor @Observable
final class CheckboxRequest {
    let workspace: Workspace
    let session: String
    let prompt: Prompt
    let box: WindowInspection.Checkbox
    let surface: UUID
    let deadline = ContinuousClock.now.advanced(by: .seconds(60))
    var proposal: EventPage.Checkbox?
    var receivedMessage = false
    var executing = false
    @ObservationIgnored var task: Task<Void, Never>?

    init(workspace: Workspace, session: String, prompt: Prompt, box: WindowInspection.Checkbox, surface: UUID) {
        self.workspace = workspace
        self.session = session
        self.prompt = prompt
        self.box = box
        self.surface = surface
    }

    var status: String {
        if executing { return "Verifying checkbox…" }
        guard let proposal else { return "Waiting for Rexy…" }
        let state = proposal.checked ? "on" : "off"
        return box.checked == proposal.checked ? "Verify the checkbox is \(state)?" : "Turn the selected checkbox \(state)?"
    }

    func cancel() {
        task?.cancel()
        task = nil
        Task { [workspace, session, prompt] in
            _ = try? await workspace.checkbox(.cancel, in: session, message: prompt.id)
        }
    }
}

extension MacWindowModel {
    func begin(_ request: CheckboxRequest) {
        control = request
        request.task = Task { [weak self, weak request] in
            guard let request else { return }
            do { try await Task.sleep(until: request.deadline, clock: .continuous) } catch { return }
            guard self?.control === request else { return }
            self?.resume()
            self?.issue = "Request expired. Inspect again before requesting a change."
        }
    }

    func receiveControl(_ page: EventPage, session: String) {
        guard let request = control, session == request.session, !request.executing else { return }
        // The stream may still be replaying earlier turns when the request starts.
        for event in page.events {
            if event.kind == "user" && event.messageId == request.prompt.id {
                request.receivedMessage = true
            } else if request.receivedMessage && ["assistant", "suspended", "user"].contains(event.kind) {
                resume()
                return
            }
        }
        guard !page.more else { return }
        if page.paused == true {
            resume()
        } else if let proposal = page.checkbox, proposal.message == request.prompt.id {
            if request.proposal == nil { request.proposal = proposal }
        } else if request.proposal != nil {
            resume()
            issue = "The request ended. Inspect again before requesting a change."
        }
    }

    func approveCheckbox() {
        guard let request = control, !request.executing, let proposal = request.proposal,
              let source, let geometry, request.surface == surfaceID,
              request.box.id == selectedBox?.id, observation?.generation == source.generation else { return }
        request.executing = true
        request.task?.cancel()
        request.task = Task { [weak self] in
            let start = ContinuousClock.now
            let server = request.workspace
            let claim = try? await server.checkbox(.claim, in: request.session, message: request.prompt.id,
                                                   action: proposal.action)
            guard !Task.isCancelled, self?.control === request else { return }
            guard claim?.active == true, claim?.action == proposal.action, claim?.checked == proposal.checked,
                  let remaining = claim?.remaining, remaining > 0 else {
                self?.resume()
                self?.issue = "Approval expired. No input sent."
                return
            }
            let deadline = min(request.deadline, start.advanced(by: .milliseconds(remaining)))
            let result = await MacControl.setCheckbox(request.box, checked: proposal.checked, source: source,
                                                      geometry: geometry, until: deadline)
            guard !Task.isCancelled, self?.control === request else { return }
            let receipt = try? await server.checkbox(result, in: request.session, message: request.prompt.id,
                                                     action: proposal.action)
            guard !Task.isCancelled, self?.control === request else { return }
            self?.control = nil
            request.task = nil
            self?.resume()
            if receipt?.active != true || result == .uncertain {
                self?.issue = "Couldn’t confirm the result. Check the original window before trying again."
            } else if result == .stale {
                self?.issue = "The control changed. No input sent. Inspect again."
            }
        }
    }
}
