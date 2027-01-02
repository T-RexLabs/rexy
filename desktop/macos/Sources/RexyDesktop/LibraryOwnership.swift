import Foundation

enum LibraryOwnership: String, CaseIterable {
    case linked = "Linked", saved = "Saved copy", authored = "Authored"
}

enum LibrarySource: String, CaseIterable {
    case terminal = "Terminal", browser = "Browser"
    case chat = "Conversation", imported = "Import", library = "Library"
}

enum LibraryAvailability: String, CaseIterable {
    case available = "Chat available", missing = "Chat unavailable", local = "No source chat"
}

extension LibraryItem {
    var ownership: LibraryOwnership {
        if saved == nil { return .linked }
        return isNote ? .authored : .saved
    }

    var sourceKind: LibrarySource {
        if isNote { return .library }
        if origin.hasPrefix("terminal/") { return .terminal }
        if origin.hasPrefix("browser/") { return .browser }
        return origin.hasPrefix("rexy#") ? .chat : .imported
    }

    var createdAt: Date? { saved ?? linkedAt }
    var updatedAt: Date? { modified ?? createdAt }

    func availability(_ chats: Set<String>) -> LibraryAvailability {
        guard sourceKind == .chat else { return .local }
        return chats.contains(origin) ? .available : .missing
    }

    /// Older saves had a label only. Resolve the original chat before using a project filter.
    func resolvingProject(in sources: [String: LibraryOrigin]) -> Self {
        guard let source = sources[origin] else { return self }
        var copy = self
        copy.projectID = source.projectID
        copy.project = source.project
        if !source.standalone { copy.projectHint = source.chat.url.deletingLastPathComponent().lastPathComponent }
        return copy
    }

    var projectKey: String {
        if let projectID { return projectID }
        return sourceKind == .chat && project != "No project" ? LibraryProject.unknown : LibraryProject.none
    }
}

struct LibraryProject: Identifiable {
    static let none = "No project"
    static let unknown = "Unavailable project"
    let id: String
    let label: String

    static func choices(_ items: [LibraryItem]) -> [Self] {
        var labels = [String: String]()
        var hints = [String: String]()
        for item in items where labels[item.projectKey] == nil {
            let key = item.projectKey
            hints[key] = item.projectHint
            labels[key] = key == none || key == unknown ? key : item.project
        }
        let counts = labels.values.reduce(into: [String: Int]()) { $0[$1, default: 0] += 1 }
        let contexts = Dictionary(grouping: labels.keys) { key in
            (labels[key] ?? "") + " · " + (hints[key] ?? "")
        }
        return labels.map { key, name in
            let duplicate = counts[name, default: 0] > 1 && key != none && key != unknown
            let context = name + " · " + (hints[key] ?? "")
            let unique = hints[key]?.isEmpty == false && contexts[context]?.count == 1
            let detail = unique ? context : name + " · " + key.prefix(6)
            return Self(id: key, label: duplicate ? detail : name)
        }.sorted { $0.label.localizedStandardCompare($1.label) == .orderedAscending }
    }
}

enum LibraryPeriod: String, CaseIterable {
    case any = "Any time", today = "Today", week = "Last 7 days", month = "Last 30 days"
    case older = "Over 30 days ago", year = "Over a year ago", unknown = "Date unknown"

    struct Interval {
        var start: Date?
        var end: Date?
        var unknown = false

        func contains(_ date: Date?) -> Bool {
            guard let date else { return unknown || (start == nil && end == nil) }
            return !unknown && date >= (start ?? .distantPast) && date < (end ?? .distantFuture)
        }
    }

    func interval(_ now: Date) -> Interval {
        let calendar = Calendar.current
        let today = calendar.startOfDay(for: now)
        let tomorrow = calendar.date(byAdding: .day, value: 1, to: today)
        let month = calendar.date(byAdding: .day, value: -29, to: today)
        switch self {
        case .any: return Interval()
        case .today: return Interval(start: today, end: tomorrow)
        case .week: return Interval(start: calendar.date(byAdding: .day, value: -6, to: today), end: tomorrow)
        case .month: return Interval(start: month, end: tomorrow)
        case .older: return Interval(end: month)
        case .year: return Interval(end: calendar.date(byAdding: .year, value: -1, to: today))
        case .unknown: return Interval(unknown: true)
        }
    }
}
