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

        init(_ server: Workspace) { self.server = server }
    }

    private var sessions = [Key: Session]()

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

    func receive(_ page: EventPage, on server: Workspace, session: String) {
        guard !sessions.isEmpty else { return }
        let key = Key(server: ObjectIdentifier(server), session: session)
        guard let state = sessions[key], page.through > state.cursor else { return }
        var completed = [(Int64, Int64, DesktopSpan, Event)]()
        for event in page.events where event.sequence > state.cursor {
            if event.kind == "user", let id = event.messageId, let span = state.waiting.removeValue(forKey: id) {
                state.active.append((event.sequence, span))
            }
            if event.kind == "assistant" || (event.kind == "suspended" && event.reason != "provider_retry_scheduled") {
                for (start, span) in state.active { completed.append((start, event.sequence, span, event)) }
                state.active.removeAll()
            }
        }
        state.cursor = page.through
        guard !completed.isEmpty || !state.active.isEmpty else { return }
        let finish = state.waiting.isEmpty && state.active.isEmpty
        if finish { sessions.removeValue(forKey: key) }
        let ongoing = state.active
        let received = UInt64(Date().timeIntervalSince1970 * 1_000_000_000)
        Task {
            let samples = await server.timings(session, through: page.through, finish: finish)
            for (start, span) in ongoing {
                Self.record(samples, after: start, through: page.through, span: span)
            }
            for (start, end, span, event) in completed {
                Self.record(samples, after: start, through: end, span: span)
                if event.kind == "assistant", let at = event.atMs {
                    span.delivered(at: received, recordedAt: at)
                }
                let cancelled = event.reason == "user_paused"
                span.finishMessage(received: received, failed: event.kind == "suspended" && !cancelled, cancelled: cancelled)
            }
        }
    }

    private static func record(_ samples: [Workspace.Timing], after start: Int64, through end: Int64, span: DesktopSpan) {
        for sample in samples where sample.input >= start && sample.input <= end {
            let operation: DesktopOperation
            switch sample.operation {
            case "model": operation = .model
            case "summary": operation = .summary
            case "tool": operation = .tool
            case "read": operation = .read
            case "program": operation = .program
            default: continue
            }
            span.interval(operation, end: sample.end, duration: sample.duration, failed: sample.failed)
        }
    }
}
#endif
