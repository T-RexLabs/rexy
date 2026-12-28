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
    public var connection: String?
    public var provider: String?
    public var projectName: String?
    public var favorite = false
    public var collapsed = false
    public var lastSession: String?

    public init() {}

    public mutating func record(_ sessions: [Session], active: String?, provider: String) {
        self.provider = provider
        lastSession = active
        rows = sessions.map {
            let concise = String($0.name.split(whereSeparator: { $0.isNewline }).first ?? "")
                .split(whereSeparator: { $0.isWhitespace }).prefix(8).joined(separator: " ")
            let title = $0.title ?? String(concise.prefix(56))
            return Row(id: $0.id, name: title.isEmpty ? "New chat" : title,
                       activity: $0.activityMs.map { Date(timeIntervalSince1970: Double($0) / 1000) })
        }
    }

    public func visible(search: String, archive: Bool) -> [Row] {
        let term = search.trimmingCharacters(in: .whitespacesAndNewlines)
        let matches = rows.filter { !hidden.contains($0.id) && archived.contains($0.id) == archive &&
            (term.isEmpty || $0.name.localizedStandardContains(term)) }
        return matches.filter { pinned.contains($0.id) } + matches.filter { !pinned.contains($0.id) }
    }
}
