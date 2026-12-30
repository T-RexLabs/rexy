import Foundation

/// A viewer of the active project's registered Markdown sources. No path is opened by the client.
public struct ProjectNotes: Sendable {
    let session: String
    let workspace: Workspace

    public struct Note: Decodable, Sendable, Identifiable {
        public struct Metadata: Decodable, Sendable {
            public let title: String?
            public let tags: [String]?
        }
        public var id: String { "\(path):\(line ?? 0)" }
        public let path: String
        public let metadata: Metadata?
        public let text: String?
        public let line: Int?
        public let revision: String?
        public let matchOffset: Int?

        public static func document(at path: String) -> Self {
            Self(path: path, metadata: nil, text: nil, line: nil, revision: nil, matchOffset: nil)
        }
    }

    public struct Results: Decodable, Sendable {
        public let items: [Note]
        public let nextAfter: String?
        public let truncated: Bool
        public let incomplete: Bool?
    }

    public struct Entry: Decodable, Sendable, Identifiable {
        public var id: String { selector }
        public let selector: String
        public let title: String?
        public let kind: String
        public let start: Int
        public let end: Int
    }

    public struct Outline: Decodable, Sendable {
        public let revision: String
        public let items: [Entry]
        public let nextOffset: Int?
    }

    public struct Passage: Decodable, Sendable {
        public let revision: String
        public let content: String
        public let nextOffset: Int?
    }

    struct Arguments: Encodable, Sendable {
        var name: String?
        var path: String?
        var include_metadata: Bool?
        var after: String?
        var query: String?
        var revision: String?
        var selector: String?
        var offset: Int?
        var at_byte: Int?
    }

    public func collections() async throws -> [String] {
        struct Catalog: Decodable {
            struct Alias: Decodable { let name: String }
            let items: [Alias]
        }
        let catalog: Catalog = try await workspace.browse(session, "discover", Arguments())
        return catalog.items.map(\.name)
    }

    public func results(_ name: String, query: String, after: String? = nil) async throws -> Results {
        if query.isEmpty {
            return try await workspace.browse(session, "list", Arguments(name: name, include_metadata: true, after: after))
        }
        guard query.utf8.count <= 256, !query.contains(where: \.isNewline) else {
            throw ClientError("Search for a single line of up to 256 bytes.")
        }
        return try await workspace.browse(session, "find", Arguments(name: name, query: query))
    }

    public func outline(_ name: String, path: String, revision: String? = nil,
                        offset: Int? = nil, at: Int? = nil) async throws -> Outline {
        try await workspace.browse(session, "outline",
            Arguments(name: name, path: path, revision: revision, offset: offset, at_byte: at))
    }

    public func read(_ name: String, path: String, revision: String, selector: String?,
                     offset: Int = 0) async throws -> Passage {
        let args = Arguments(name: name, path: path, revision: revision, selector: selector, offset: offset)
        let result: Passage = try await workspace.browse(session, "read", args)
        guard result.revision == revision else { throw ClientError("This note changed. Reload the note.") }
        return result
    }
}
