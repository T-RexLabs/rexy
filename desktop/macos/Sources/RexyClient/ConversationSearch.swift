import Foundation

/// A temporary match in a visible conversation. Never save excerpts in the sidebar index.
public struct ConversationMatch: Equatable, Sendable {
    public let sequence: Int64?
    public let excerpt: String

    public init?(text: String, term: String, sequence: Int64? = nil) {
        guard !term.isEmpty, let range = text.localizedStandardRange(of: term) else { return nil }
        let start = text.index(range.lowerBound, offsetBy: -18, limitedBy: text.startIndex) ?? text.startIndex
        let end = text.index(start, offsetBy: 74, limitedBy: text.endIndex) ?? text.endIndex
        let words = text[start..<end].split(whereSeparator: \.isWhitespace).joined(separator: " ")
        excerpt = (start == text.startIndex ? "" : "…") + words + (end == text.endIndex ? "" : "…")
        self.sequence = sequence
    }

    public static func find(in events: [Event], term: String, offline: Bool) -> Self? {
        for event in events.reversed() {
            guard let text = event.text, event.kind == "user" || event.kind == "assistant" else { continue }
            let content = event.kind == "user"
                ? ReviewRequest.caption(text, offline: offline) ?? ReviewRequest.chatCaption(text) ?? text
                : text
            guard let hit = Self(text: content, term: term, sequence: event.sequence) else { continue }
            #if os(macOS)
            // Format only a hit, before trimming its excerpt. A cut through a
            // Markdown span would otherwise leave unmatched punctuation.
            if event.kind == "assistant",
               let rendered = try? AttributedString(markdown: content,
                   options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)),
               let visible = Self(text: String(rendered.characters), term: term, sequence: event.sequence) {
                return visible
            }
            #endif
            return hit
        }
        return nil
    }
}

extension Workspace {
    /// Read the existing connection's event pages without opening sessions,
    /// changing modes, invoking a provider, or keeping a second transcript.
    public func messageMatch(in id: String, term: String, offline: Bool) async throws -> ConversationMatch? {
        guard !term.isEmpty else { return nil }
        var cursor: Int64 = 0
        var latest: ConversationMatch?
        while true {
            try Task.checkCancellation()
            let page = try await events(id, after: cursor)
            guard page.mode == "plan" || page.mode == "review" else { return nil }
            if let match = ConversationMatch.find(in: page.events, term: term, offline: offline) {
                latest = match
            }
            guard page.more else { return latest }
            guard page.through > cursor else { throw ClientError("Conversation search stopped at an incomplete page.") }
            cursor = page.through
        }
    }
}
