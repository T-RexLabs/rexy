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

    // Older "access" values tracked the last chat choice, without explicit consent
    // to grant that permission to future chats. Only use the project default.
    private var explicitAccess: FileAccess?
    private var directory: Workspace.DirectoryID?

    public mutating func rememberAccess(_ choice: FileAccess, in root: URL) {
        directory = try? Workspace.DirectoryID(root)
        explicitAccess = choice
    }

    public func newChatAccess(in root: URL) -> FileAccess {
        guard let directory, directory == (try? Workspace.DirectoryID(root)) else { return .readOnly }
        return explicitAccess ?? .readOnly
    }

    public var rows: [Row] = []
    public var pinned: Set<String> = []
    public var archived: Set<String> = []
    public var hidden: Set<String> = []
    public var removedFromSidebar: Bool?
    private var draftDates: [String: Date]?
    private var unread: [String: Set<String>]?

    public func isUnread(_ id: String, connection: String) -> Bool {
        unread?[connection]?.contains(id) == true
    }

    public mutating func setUnread(_ value: Bool, for id: String, connection: String) {
        if value {
            if unread == nil { unread = [:] }
            unread?[connection, default: []].insert(id)
        } else {
            unread?[connection]?.remove(id)
        }
    }

    public mutating func forget(_ id: String, connection: String) {
        providerOverrides?[connection]?[id] = nil
        draftDates?[id] = nil
        setUnread(false, for: id, connection: connection)
        pending?[connection]?.incoming.removeAll { $0.id == id }
        pending?[connection]?.titles[id] = nil
        relocated?.remove(id)
        movedTitles?[id] = nil
        archived.remove(id)
        pinned.remove(id)
        hidden.remove(id)
        guard connectionKey == connection else { return }
        rows.removeAll { $0.id == id }
        if lastSession == id { lastSession = nil }
    }

    public var previewOrigin: String?
    public var relocated: Set<String>?
    public var movedTitles: [String: String]?
    // A background move creates the destination session only when the user opens it.
    private struct Pending: Codable, Equatable, Sendable {
        var incoming: [Row] = []
        var titles: [String: String] = [:]
    }
    private var pending: [String: Pending]?

    public func isIncoming(_ id: String) -> Bool {
        pending?[connectionKey]?.incoming.contains { $0.id == id } == true
    }

    public func pendingTitle(_ id: String, connection: String) -> String? {
        pending?[connection]?.titles[id]
    }

    public mutating func clearTitle(_ id: String) {
        let key = connectionKey
        pending?[key]?.titles[id] = nil
    }

    public mutating func setTitle(_ title: String, for id: String) {
        guard let index = rows.firstIndex(where: { $0.id == id }) else { return }
        let key = connectionKey
        if pending == nil { pending = [:] }
        pending?[key, default: Pending()].titles[id] = title
        rows[index] = Row(id: id, name: title, activity: rows[index].activity)
        if let position = pending?[key]?.incoming.firstIndex(where: { $0.id == id }) {
            pending?[key]?.incoming[position] = rows[index]
        }
    }

    public mutating func receive(_ row: Row, as id: String) {
        let key = connectionKey
        if pending == nil { pending = [:] }
        let copy = Row(id: id, name: row.name, activity: row.activity)
        pending?[key, default: Pending()].incoming.insert(copy, at: 0)
        rows.insert(copy, at: 0)
        // An untitled draft should still get its first message as a title after sending.
        if row.name != "New conversation" || row.activity != nil {
            if row.name.utf8.count <= 160 { setTitle(row.name, for: id) }
            else {
                if movedTitles == nil { movedTitles = [:] }
                movedTitles?[id] = row.name
            }
        }
        removedFromSidebar = nil
        collapsed = false
    }

    public var localOnly: Bool?
    // The original connection names the on-disk history. Changing who answers
    // must never change where we find messages, drafts, tabs or Library items.
    public var connection: String?
    private var providerOverrides: [String: [String: String]]?

    public func providerSlot(for id: String?) -> String? {
        guard let connection, let id else { return connection }
        return providerOverrides?[connection]?[id] ?? connection
    }

    public mutating func route(_ id: String, to slot: String) {
        guard let connection else { return }
        if slot == connection {
            providerOverrides?[connection]?[id] = nil
        } else {
            if providerOverrides == nil { providerOverrides = [:] }
            providerOverrides?[connection, default: [:]][id] = slot
        }
    }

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
        for session in sessions where !hidden.contains(session.id) && !archived.contains(session.id) &&
            relocated?.contains(session.id) != true {
            if connectionKey == connection, session.id == lastSession { return session.id }
            if fallback == nil { fallback = session.id }
        }
        return fallback
    }

    public mutating func record(_ sessions: [Session], active: String?, provider: String, firstMessage: String? = nil) {
        let previous = self.provider == provider ? Dictionary(rows.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first }) : [:]
        self.provider = provider
        lastSession = active
        let key = connectionKey
        let live = Set(sessions.map(\.id))
        // A new conversation has no server timestamp until the first message.
        // Remember creation once so revisiting an older draft does not move it.
        let undated = Set(sessions.filter { $0.activityMs == nil }.map(\.id))
        draftDates = draftDates?.filter { undated.contains($0.key) }
        if let active, undated.contains(active), previous[active] == nil, draftDates?[active] == nil {
            if draftDates == nil { draftDates = [:] }
            draftDates?[active] = Date()
        }
        pending?[key]?.incoming.removeAll { live.contains($0.id) }
        let waiting = pending?[key]?.incoming ?? []
        let pendingTitles = pending?[key]?.titles
        rows = waiting + sessions.map {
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
            let title = pendingTitles?[$0.id] ?? $0.title ?? inherited ?? String(concise.prefix(56))
            return Row(id: $0.id, name: title.isEmpty ? "New chat" : title,
                       activity: $0.activityMs.map { Date(timeIntervalSince1970: Double($0) / 1000) })
        }
    }

    private func includes(_ id: String, archive: Bool) -> Bool {
        relocated?.contains(id) != true && !hidden.contains(id) && archived.contains(id) == archive
    }

    // Collapsed folders need a badge, but no sorting or draft lookups.
    public func unreadCount(archive: Bool) -> Int {
        guard let ids = unread?[connectionKey], !ids.isEmpty else { return 0 }
        return rows.lazy.filter { ids.contains($0.id) && includes($0.id, archive: archive) }.count
    }

    public func visible(search: String, archive: Bool, matching: Set<String> = []) -> [Row] {
        let term = search.trimmingCharacters(in: .whitespacesAndNewlines)
        let matches = rows.filter { includes($0.id, archive: archive) &&
            (term.isEmpty || matching.contains($0.id) || $0.name.localizedStandardContains(term)) }
        let sorted = matches.sorted {
            let left = $0.activity ?? draftDates?[$0.id] ?? .distantPast
            let right = $1.activity ?? draftDates?[$1.id] ?? .distantPast
            return left > right
        }
        return sorted.filter { pinned.contains($0.id) } + sorted.filter { !pinned.contains($0.id) }
    }
}
