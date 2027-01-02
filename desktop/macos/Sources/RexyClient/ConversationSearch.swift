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

    /// One local page is sufficient for a browsing preview. Do not expose
    /// tool payloads, prompt wrappers or attachment contents in the excerpt.
    public static func preview(in events: [Event], offline: Bool, title: String) -> String? {
        for event in events.reversed() {
            guard let text = event.text, event.kind == "user" || event.kind == "assistant" else { continue }
            let source = event.kind == "user" ? caption(text, offline: offline) : text
            let sample = source.prefix(240).split(whereSeparator: \.isWhitespace).joined(separator: " ")
            if sample.isEmpty || sample == title { continue }
            return sample + (!source.dropFirst(240).isEmpty ? "…" : "")
        }
        return nil
    }

    private static func caption(_ text: String, offline: Bool) -> String {
        ReviewRequest.caption(text, offline: offline) ?? ReviewRequest.chatCaption(text) ?? text
    }

    public static func find(in events: [Event], term: String, offline: Bool) -> Self? {
        for event in events.reversed() {
            guard let text = event.text, event.kind == "user" || event.kind == "assistant" else { continue }
            let content = event.kind == "user"
                ? caption(text, offline: offline)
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
            guard FileAccess(rawValue: page.mode ?? "") != nil else { return nil }
            if let match = ConversationMatch.find(in: page.events, term: term, offline: offline) {
                latest = match
            }
            guard page.more else { return latest }
            guard page.through > cursor else { throw ClientError("Conversation search stopped at an incomplete page.") }
            cursor = page.through
        }
    }
}

/// Pages of local chat text. Does not connect a workspace or load a provider.
public struct StoredMessages: Decodable, Sendable {
    public let events: [Event]
    public let pending: Bool
    public let through: Int64
    public let more: Bool

    public static func read(binary: URL, sessions: URL, project: URL, connection: String,
                            id: String, after: Int64, library: Bool = false) async throws -> Self {
        let failure = "Couldn’t read this conversation from local history."
        let state = try directory(sessions, connection: connection, failure: failure)
        let args = ["desktop-messages", "--project", project.path, "--state", state.path,
                    "--session", id, "--after", String(after)] + (library ? ["--library"] : [])
            + (connection == "offline" ? ["--offline"] : [])
        let data = try await Helper.run(binary, arguments: args, environment: ["PATH": "/usr/bin:/bin"],
                                        timeout: 10, failure: failure)
        let page = try JSONDecoder().decode(Self.self, from: data)
        guard !page.more || page.through > after else { throw ClientError(failure) }
        return page
    }

    /// Read one admitted set by identity. Browsing never loads the image payloads into the client.
    public static func images(binary: URL, sessions: URL, project: URL, connection: String,
                              id: String, sequence: Int64) async throws -> [String] {
        let failure = "Couldn’t load the original images for this message."
        let state = try directory(sessions, connection: connection, failure: failure)
        let args = ["desktop-messages", "--project", project.path, "--state", state.path,
                    "--session", id, "--after", "0", "--images-at", String(sequence)]
            + (connection == "offline" ? ["--offline"] : [])
        let data = try await Helper.run(binary, arguments: args, environment: ["PATH": "/usr/bin:/bin"],
                                        timeout: 10, failure: failure)
        return try JSONDecoder().decode([String].self, from: data)
    }

    private static func directory(_ sessions: URL, connection: String, failure: String) throws -> URL {
        var state = sessions
        if connection != "offline", connection != "configured" {
            guard !connection.isEmpty, connection.allSatisfy({ $0.isLetter || $0.isNumber || "-_".contains($0) }) else {
                throw ClientError(failure)
            }
            state.appendPathComponent(connection, isDirectory: true)
            do {
                let info = try state.resourceValues(forKeys: [.isSymbolicLinkKey, .isDirectoryKey])
                guard info.isSymbolicLink != true, info.isDirectory == true else { throw ClientError(failure) }
            } catch CocoaError.fileReadNoSuchFile {
                throw ClientError("Rexy can’t find the saved history on this Mac. Restore your RexyDesktop data from a backup or start a new chat.")
            }
        }
        return state
    }

    public static func delete(binary: URL, sessions: URL, connection: String,
                              visits: [(project: String, session: String)]) async throws {
        guard !visits.isEmpty else { return }
        let failure = "Couldn’t delete this conversation. Check that its projects are available and no work is running."
        let state = try directory(sessions, connection: connection, failure: failure)
        let args = ["desktop-delete", "--state", state.path] + (connection == "offline" ? ["--offline"] : [])
        let input = try JSONEncoder().encode(visits.map { ["project": $0.project, "session": $0.session] })
        let data = try await Helper.run(binary, arguments: args, environment: ["PATH": "/usr/bin:/bin"],
                                        input: input, timeout: 30, failure: failure)
        guard try JSONDecoder().decode(Bool.self, from: data) else { throw ClientError(failure) }
    }
}
