#if DEBUG
import Foundation
import RexyClient

/// Match worker input sequences to the messages actually consumed. A queued
/// message must not inherit the work that was running when it was sent.
@MainActor
final class MessageTraces {
    private struct Key: Hashable {
        let server: ObjectIdentifier
        let session: String
    }

    private final class Session {
        weak var server: Workspace?
        var waiting: [String: DesktopSpan] = [:]
        var active: [(Int64, DesktopSpan)] = []
        var cursor: Int64 = 0
        var drain: Task<Void, Never>?
        var wait = ActivationWait()

        init(_ server: Workspace) { self.server = server }
    }

    private var sessions = [Key: Session]()
    private var appearances = [Key: (sequence: Int64, span: DesktopSpan)]()

    func appeared(_ sequence: Int64, on server: Workspace, session: String) {
        let key = Key(server: ObjectIdentifier(server), session: session)
        guard appearances[key]?.sequence == sequence else { return }
        appearances.removeValue(forKey: key)?.span.end()
    }

    func start(_ trace: DesktopSpan, message: String, on server: Workspace, session: String) async {
        sessions = sessions.filter { $0.value.server != nil }
        let key = Key(server: ObjectIdentifier(server), session: session)
        let state = sessions[key] ?? Session(server)
        guard sessions.count < 32 || sessions[key] != nil, state.waiting.count < 32 else { return }
        sessions[key] = state
        state.waiting[message] = trace
        _ = await server.timings(session, through: 0, finish: false)
    }

    func reject(_ message: String, on server: Workspace, session: String) {
        let key = Key(server: ObjectIdentifier(server), session: session)
        guard let state = sessions[key] else { return }
        state.waiting[message] = nil
        if state.active.isEmpty && state.waiting.isEmpty {
            sessions.removeValue(forKey: key)
            Task { _ = await server.timings(session, through: 0, finish: true) }
        }
    }

    func stop() {
        for (key, state) in sessions {
            guard let server = state.server else { continue }
            Task { _ = await server.timings(key.session, through: 0, finish: true) }
        }
        sessions.removeAll()
    }

    func receive(_ page: EventPage, on server: Workspace, session: String, foreground: Bool = true) {
        guard !sessions.isEmpty else { return }
        let key = Key(server: ObjectIdentifier(server), session: session)
        guard let state = sessions[key], page.through > state.cursor else { return }
        var completed = [(Int64, Int64, DesktopSpan, Event)]()
        for event in page.events where event.sequence > state.cursor {
            if event.kind == "user", let id = event.messageId, let span = state.waiting.removeValue(forKey: id) {
                state.active.append((event.sequence, span))
            }
            if state.wait.continues(event, span: state.active.last?.1) { continue }
            if event.kind == "assistant" || event.kind == "suspended" {
                for (start, span) in state.active { completed.append((start, event.sequence, span, event)) }
                state.active.removeAll()
            }
        }
        state.cursor = page.through
        guard !completed.isEmpty || !state.active.isEmpty else { return }
        let finish = state.waiting.isEmpty && state.active.isEmpty
        if finish { sessions.removeValue(forKey: key) }
        let ongoing = state.active
        if foreground, let (_, _, trace, event) = completed.last, event.kind == "assistant",
           appearances.count < 32, let presentation = trace.child(.answerAppear) {
            appearances[key] = (event.sequence, presentation)
            Task { [weak self] in
                try? await Task.sleep(for: .seconds(5))
                if self?.appearances[key]?.span === presentation {
                    self?.appearances.removeValue(forKey: key)?.span.finish(cancelled: true)
                }
            }
        }
        let received = UInt64(Date().timeIntervalSince1970 * 1_000_000_000)
        let previous = state.drain
        state.drain = Task {
            await previous?.value
            let samples = await server.timings(session, through: page.through, finish: finish)
            // Steering can consume several messages before a single answer.
            // Attribute each physical call once, to the latest contributing input.
            let owners = completed.map { ($0.0, $0.1, $0.2) } + ongoing.map { ($0.0, page.through, $0.1) }
            for sample in samples {
                if let (_, _, span) = owners.last(where: { $0.0 <= sample.input && sample.input <= $0.1 }) {
                    Self.record(sample, span: span)
                }
            }
            for (_, _, span, event) in completed {
                if event.kind == "assistant", let at = event.atMs {
                    span.delivered(at: received, recordedAt: at)
                }
                let cancelled = event.reason == "user_paused"
                span.finishMessage(received: received, failed: event.kind == "suspended" && !cancelled, cancelled: cancelled)
            }
        }
    }

    static func record(_ sample: Workspace.Timing, span: DesktopSpan) {
        let operation: DesktopOperation
        switch sample.operation {
        case "model": operation = .model
        case "summary": operation = .summary
        case "tool": operation = .tool
        case "read": operation = .read
        case "program": operation = .program
        case "inbox": operation = .inbox
        case "route": operation = .route
        case "catalog": operation = .catalog
        case "context": operation = .context
        case "memory": operation = .memory
        case "classify": operation = .classify
        case "persist": operation = .persist
        case "policy": operation = .policy
        case "permission": operation = .permission
        case "retry": operation = .retry
        case "requeue": operation = .requeue
        case "child": operation = .child
        default: return
        }
        var counts = [DesktopCount: Int]()
        for (name, value) in sample.counts ?? [:] where value >= 0 {
            if let key = DesktopCount(rawValue: name) { counts[key] = value }
        }
        span.interval(operation, end: sample.end, duration: sample.duration, failed: sample.failed, counts: counts)
    }
}

/// Automatic wakes belong to the same message. Use recorded server times
/// so event polling does not add to the observed wait.
struct ActivationWait {
    private var pending: (DesktopOperation, UInt64)?

    @MainActor
    mutating func continues(_ event: Event, span: DesktopSpan?) -> Bool {
        guard let span else { return false }
        let at = event.atMs.flatMap { ms -> UInt64? in
            guard ms > 0, UInt64(ms) <= UInt64.max / 1_000_000 else { return nil }
            return UInt64(ms) * 1_000_000
        }
        if event.kind == "started", let (operation, start) = pending {
            pending = nil
            if let at, at >= start {
                span.interval(operation, end: at, duration: at - start)
            }
        }
        if event.kind == "assistant" { pending = nil }
        guard event.kind == "suspended" else { return false }
        pending = nil
        switch event.reason {
        case "provider_retry_scheduled": pending = at.map { (.retryDelay, $0) }
        case "subagent_wait": pending = at.map { (.childWait, $0) }
        case "next_model_route", "task_qualification_pending": break
        default: return false
        }
        return true
    }
}

struct MessageTotals {
    private var counts: [DesktopCount: Int] = [:]

    mutating func include(_ operation: DesktopOperation, counts fields: [DesktopCount: Int], failed: Bool) {
        add(.samplesDropped, fields[.samplesDropped])
        switch operation {
        case .model, .classify, .summary:
            add(.modelCalls, 1)
            if fields[.retryIndex, default: 0] > 0 { add(.retries, 1) }
            for key in [DesktopCount.inputTokens, .outputTokens, .cachedTokens, .reasoningTokens,
                        .cacheWriteTokens, .cacheReadReports, .toolsRequested, .wireBytes] {
                add(key, fields[key])
            }
        case .read, .tool, .program:
            add(.toolCalls, 1)
            if failed { add(.toolFailures, 1) }
            add(.nestedCalls, fields[.nested])
            add(.argumentBytes, fields[.argumentBytes])
            add(.resultBytes, fields[.resultBytes])
        case .child:
            add(.childCalls, 1)
        case .requeue:
            add(.requeues, 1)
        default: break
        }
    }

    private mutating func add(_ key: DesktopCount, _ value: Int?) {
        guard let value else { return }
        let (sum, overflow) = counts[key, default: 0].addingReportingOverflow(value)
        counts[key] = overflow ? Int.max : sum
    }

    func finished(failed: Bool, cancelled: Bool) -> [DesktopCount: Int] {
        var result = counts
        for key in [DesktopCount.modelCalls, .toolCalls, .toolFailures, .retries, .nestedCalls, .childCalls] {
            result[key] = counts[key] ?? 0
        }
        result[.failed] = failed ? 1 : 0
        result[.cancelled] = cancelled ? 1 : 0
        return result
    }
}
#endif
