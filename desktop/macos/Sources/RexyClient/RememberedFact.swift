import Foundation

public struct RememberedFact: Decodable, Identifiable, Equatable, Sendable {
    public let workspace: String
    public let key: String
    public let revision: Int64
    public let text: String
    public let origin: String
    public let updatedAtMs: Int64
    public var id: String { workspace + ":" + key }
}

public struct FactPage: Decodable, Sendable {
    public let items: [RememberedFact]
    public let owner: String
    public let more: Bool
    public let request: Int64?
    public let retrieve: Int
    public let capture: Bool
}

public enum FactQuery: Sendable {
    case saved(String, offset: Int)
    case preview(String)
    case last
}

public enum FactChange: Sendable {
    case add(String)
    case edit(RememberedFact, String)
    case forget(RememberedFact)
}

// The complete reviewed row travels back to the server for an atomic comparison.
struct FactAction: Encodable, Sendable {
    struct Previous: Encodable, Sendable {
        let workspace: String
        let key: String
        let revision: Int64
        let text: String
        let origin: String
        let updated_at_ms: Int64

        init(_ fact: RememberedFact) {
            workspace = fact.workspace
            key = fact.key
            revision = fact.revision
            text = fact.text
            origin = fact.origin
            updated_at_ms = fact.updatedAtMs
        }
    }

    let kind: String
    var query: String?
    var offset: Int?
    var key: String?
    var text: String?
    var previous: Previous?

    init(_ request: FactQuery) {
        switch request {
        case .saved(let term, let start):
            kind = "list"
            query = term
            offset = start
        case .preview(let draft):
            kind = "preview"
            text = draft
        case .last: kind = "last"
        }
    }

    init(_ change: FactChange) {
        switch change {
        case .add(let content):
            kind = "add"
            key = UUID().uuidString
            text = content
        case .edit(let fact, let content):
            kind = "edit"
            previous = Previous(fact)
            text = content
        case .forget(let fact):
            kind = "forget"
            previous = Previous(fact)
        }
    }
}
