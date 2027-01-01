import Foundation

public struct Session: Decodable, Identifiable, Sendable, Equatable {
    public let session: String
    public let title: String?
    public let fallbackTitle: String?
    public let activityMs: Int64?
    public let preview: String?
    public var id: String { session }

    public var name: String {
        title ?? fallbackTitle ?? preview ?? "New conversation"
    }
}

public struct Event: Decodable, Identifiable, Sendable {
    public let sequence: Int64
    public let atMs: Int64?
    public let kind: String
    public let text: String?
    public let name: String?
    public let reason: String?
    public let detail: String?
    public let messageId: String?
    public let imageCount: Int?
    public let editDiffId: Int64?
    /// Activity can identify a proposal before it has an applied diff.
    public private(set) var activityEditId: Int64?
    public struct Generation: Decodable, Sendable {
        public let outputTokens: UInt32
        public let durationMs: UInt32?

        public var tokensPerSecond: Double? {
            guard let durationMs, durationMs > 0 else { return nil }
            return Double(outputTokens) * 1000 / Double(durationMs)
        }
    }
    public let generation: Generation?
    public let turnElapsedMs: UInt64?
    public private(set) var outcome: String?
    public private(set) var toolLabel: String?
    public private(set) var toolSummary: String?

    fileprivate mutating func describe(_ record: EventPage.Activity.Record, call: EventPage.Activity.Call?) {
        outcome = record.outcome ?? outcome
        toolSummary = record.summary
        activityEditId = record.editId
        if call?.name == name { toolLabel = call?.label }
    }

    public var isProviderFailure: Bool {
        needsProviderSignIn || (reason?.hasPrefix("provider_") == true && reason != "provider_retry_scheduled")
    }

    public var id: Int64 { sequence }

    public var needsProviderSignIn: Bool {
        reason == "provider_unauthorized" || reason == "chatgpt_account_needs_attention"
    }
}

public enum ControlRole: String, Codable, Sendable {
    case checkbox, text, scroll
}

public struct EventPage: Decodable, Sendable {
    public struct WindowPlan: Decodable, Sendable, Equatable {
        public struct Step: Decodable, Sendable, Equatable {
            public let target: Int
            public let value: String
        }
        public let message: String
        public let action: String
        public let steps: [Step]
    }
    public struct LibraryRequest: Decodable, Sendable {
        public let message: String
        public let action: String
        public let arguments: String
        public let write: Bool
    }
    public let library: LibraryRequest?
    public let windowPlan: WindowPlan?
    public struct Checkbox: Decodable, Sendable {
        public let message: String
        public let action: String
        public let checked: Bool
    }
    public let checkbox: Checkbox?
    public struct Conversation: Decodable, Sendable { public let waiting: Int }
    public let conversation: Conversation?
    public struct Activity: Decodable, Sendable {
        public struct Work: Decodable, Sendable {
            public let step: String?
            public let id: String?
            public let name: String?
        }
        struct Call: Decodable, Sendable {
            let id: String
            let name: String
            let label: String?
        }
        struct Record: Decodable, Sendable {
            let sequence: Int64
            let kind: String
            let name: String?
            let outcome: String?
            let callId: String?
            let editId: Int64?
            let summary: String?
        }
        let toolCalls: [Call]?
        let records: [Record]?
        public let work: Work?
        public let workStartedAtMs: Int64?
        public let taskStage: String?
        public let summarizing: Bool?
    }
    public let activity: Activity?
    public let paused: Bool?
    public let contextWindowTokens: Int?
    public let through: Int64
    public let more: Bool
    public let events: [Event]
    public let draft: String?
    public let mode: String?
    public let edits: [EditSummary]?
    public let fallbackTitle: String?
}

public struct Transcript: Sendable {
    public private(set) var cursor: Int64 = 0
    public private(set) var rows: [ConversationRow] = []
    public private(set) var messages: [Event] = []
    public private(set) var draft: String?
    private var calls: [String: EventPage.Activity.Call] = [:]
    private var stopped: Event?
    private var replaying = false

    public var providerFailure: Event? { replaying ? nil : stopped }

    /// Only show the server's display label for the exact dispatch still in flight.
    public func activeToolLabel(for work: EventPage.Activity.Work) -> String? {
        guard work.step == "tool", let id = work.id, let call = calls[id],
              call.name == work.name, let label = call.label, !label.isEmpty else { return nil }
        return label
    }

    public mutating func didRetry(_ sequence: Int64) {
        // A new failure can arrive before the previous resume receipt.
        if stopped?.sequence == sequence { stopped = nil }
    }

    public init() {}

    public mutating func receiveHistory(_ page: StoredMessages) {
        for event in page.events where event.sequence > cursor && (event.kind == "user" || event.kind == "assistant") {
            messages.append(event)
            ConversationRow.append(event, to: &rows)
        }
        cursor = max(cursor, page.through)
    }

    public mutating func receive(_ page: EventPage) {
        guard page.through >= cursor else { return }
        replaying = page.more
        // Draft changes can arrive without a new durable event.
        draft = page.draft
        // A dispatch and its result can arrive on separate pages or finish out of order.
        for call in page.activity?.toolCalls ?? [] { calls[call.id] = call }
        var records: [Int64: EventPage.Activity.Record] = [:]
        for record in page.activity?.records ?? [] where record.kind == "tool" {
            records[record.sequence] = record
        }
        for var event in page.events where event.sequence > cursor {
            if event.kind == "tool", let record = records[event.sequence], record.name == event.name {
                let call = record.callId.flatMap { calls.removeValue(forKey: $0) }
                event.describe(record, call: call)
            }
            // A suspended run also emits "ended". Only a new turn supersedes its retry.
            switch event.kind {
            case "suspended":
                stopped = event.isProviderFailure ? event : nil
            case "started", "assistant", "user":
                // Leave the suspension in history, but join the resumed work to the same question.
                if event.kind != "user", let last = rows.last?.first, last.kind == "suspended",
                   last.reason == "user_paused" || last.reason == "provider_retry_scheduled" || last.isProviderFailure {
                    rows.removeLast()
                }
                stopped = nil
            default:
                break
            }
            if ["user", "assistant", "tool", "suspended"].contains(event.kind) {
                messages.append(event)
                ConversationRow.append(event, to: &rows)
            }
        }
        cursor = page.through
    }
}

public struct Prompt: Sendable {
    public let id: String
    public let text: String

    public let images: [String]
    public static func validateImages(_ images: [String]) throws {
        guard images.count <= 8, images.reduce(0, { $0 + $1.utf8.count }) <= 3_932_160 else {
            throw ClientError("Attach at most eight images totaling 3.75 MiB after encoding.")
        }
    }

    public init(_ text: String, images: [String] = []) throws {
        try Self.validateImages(images)
        self.images = images
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.utf8.count <= 4096 else {
            throw ClientError("Enter a message between 1 and 4,096 UTF-8 bytes.")
        }
        self.id = UUID().uuidString
        self.text = trimmed
    }
}

public struct ClientError: LocalizedError, Sendable {
    public let errorDescription: String?

    public init(_ description: String) {
        errorDescription = description
    }
}
