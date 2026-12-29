import Foundation

public struct ProjectHistory: Codable, Equatable, Sendable {
    public struct Row: Identifiable, Codable, Equatable, Sendable {
        public let id: String
        public let name: String
        public let activity: Date?

        public func age(at now: Date) -> String {
            guard let activity else { return "" }
            let minutes = max(0, Int(now.timeIntervalSince(activity) / 60))
            if minutes < 1 { return "Now" }
            if minutes < 60 { return "\(minutes)m" }
            if minutes < 1440 { return "\(minutes / 60)h" }
            return "\(minutes / 1440)d"
        }
    }

    public var rows: [Row] = []
    public var pinned: Set<String> = []
    public var archived: Set<String> = []
    public var hidden: Set<String> = []
    public var removedFromSidebar: Bool?
    public var trash: [String: Set<String>]?
    public var trashed: Set<String> { trash?[connectionKey] ?? [] }

    public mutating func moveToTrash(_ id: String) {
        let key = connectionKey
        if trash == nil { trash = [:] }
        trash?[key, default: []].insert(id)
        archived.remove(id)
        pinned.remove(id)
        if lastSession == id { lastSession = nil }
    }

    public mutating func restore(_ id: String) {
        let key = connectionKey
        trash?[key]?.remove(id)
        collapsed = false
    }

    public var previewOrigin: String?
    public var relocated: Set<String>?
    public var movedTitles: [String: String]?
    public var localOnly: Bool?
    public var connection: String?
    public var provider: String?
    public var projectName: String?
    public var favorite = false
    public var collapsed = false
    public var lastSession: String?

    public init() {}

    public var connectionKey: String {
        connection ?? (provider == "offline" ? "offline" : "configured")
    }

    /// Only the live catalog can confirm that a saved conversation still exists.
    public func preferredSession(in sessions: [Session], connection: String) -> String? {
        var fallback: String?
        let deleted = trash?[connection] ?? []
        for session in sessions where !deleted.contains(session.id) && !hidden.contains(session.id) && !archived.contains(session.id) && relocated?.contains(session.id) != true {
            if connectionKey == connection, session.id == lastSession { return session.id }
            if fallback == nil { fallback = session.id }
        }
        return fallback
    }

    public mutating func record(_ sessions: [Session], active: String?, provider: String, firstMessage: String? = nil) {
        let previous = self.provider == provider ? Dictionary(rows.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first }) : [:]
        self.provider = provider
        lastSession = active
        rows = sessions.map {
            var name = $0.name
            if $0.title == nil, name == ReviewRequest.proposalTitle {
                // A manual title always wins. The server fallback otherwise describes
                // the shared prompt wrapper for every annotation-first conversation.
                if $0.id == active, let firstMessage, let caption = ReviewRequest.caption(firstMessage, offline: false) {
                    name = caption.components(separatedBy: ". ").first ?? caption
                } else if let saved = previous[$0.id] {
                    name = saved
                }
            }
            let concise = String(name.split(whereSeparator: { $0.isNewline }).first ?? "")
                .split(whereSeparator: { $0.isWhitespace }).prefix(8).joined(separator: " ")
            let inherited = movedTitles?[$0.id]
            let title = $0.title ?? inherited ?? String(concise.prefix(56))
            return Row(id: $0.id, name: title.isEmpty ? "New chat" : title,
                       activity: $0.activityMs.map { Date(timeIntervalSince1970: Double($0) / 1000) })
        }
    }

    public func visible(search: String, archive: Bool, matching: Set<String> = []) -> [Row] {
        let term = search.trimmingCharacters(in: .whitespacesAndNewlines)
        let matches = rows.filter { !trashed.contains($0.id) && relocated?.contains($0.id) != true && !hidden.contains($0.id) && archived.contains($0.id) == archive &&
            (term.isEmpty || matching.contains($0.id) || $0.name.localizedStandardContains(term)) }
        return matches.filter { pinned.contains($0.id) } + matches.filter { !pinned.contains($0.id) }
    }
}
