import Foundation

public struct Session: Decodable, Identifiable, Sendable {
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
    public let kind: String
    public let text: String?
    public let name: String?
    public let reason: String?
    public let detail: String?
    public let messageId: String?
    public var id: Int64 { sequence }

    public var needsProviderSignIn: Bool {
        reason == "provider_unauthorized" || reason == "chatgpt_account_needs_attention"
    }
}

public struct EventPage: Decodable, Sendable {
    public struct Conversation: Decodable, Sendable { public let waiting: Int }
    public let conversation: Conversation?
    public struct Activity: Decodable, Sendable { public struct Work: Decodable, Sendable {}
        public let work: Work?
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
    private var stopped: Event?
    private var replaying = false

    public var providerFailure: Event? { replaying ? nil : stopped }

    public mutating func didRetry(_ sequence: Int64) {
        // A new failure can arrive before the previous resume receipt.
        if stopped?.sequence == sequence { stopped = nil }
    }

    public init() {}

    public mutating func receive(_ page: EventPage) {
        guard page.through >= cursor else { return }
        replaying = page.more
        // Draft changes can arrive without a new durable event.
        draft = page.draft
        for event in page.events where event.sequence > cursor {
            // A suspended run also emits "ended". Only a new turn supersedes its retry.
            switch event.kind {
            case "suspended":
                let provider = event.reason?.hasPrefix("provider_") == true && event.reason != "provider_retry_scheduled"
                stopped = provider || event.needsProviderSignIn ? event : nil
            case "started", "user", "assistant":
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
    public init(_ text: String, images: [String] = []) throws {
        guard images.count <= 8, images.reduce(0, { $0 + $1.utf8.count }) <= 3_932_160 else {
            throw ClientError("Attach at most eight images totaling 3.75 MiB after encoding.")
        }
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
