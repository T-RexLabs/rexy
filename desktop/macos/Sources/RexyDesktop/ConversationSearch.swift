import RexyClient
import SwiftUI

extension DesktopModel {
    func searchMessages(_ chat: SidebarChat, term: String) async throws -> ConversationMatch? {
        let id = chat.id
        guard let item = projects[chat.url.path], item.connectionKey == chat.connection else { return nil }
        let offline = chat.connection == "offline"
        if !item.isIncoming(id) {
            if chat.url == root, connectionKey == chat.connection, let workspace, !disconnected {
                if let hit = try await workspace.messageMatch(in: id, term: term, offline: offline) { return hit }
            } else {
                var cursor: Int64 = 0
                var latest: ConversationMatch?
                while true {
                    try Task.checkCancellation()
                    let page = try await StoredMessages.read(binary: serverURL(), sessions: sessionsDirectory(),
                                                             project: chat.url, connection: chat.connection, id: id, after: cursor)
                    if let hit = ConversationMatch.find(in: page.events, term: term, offline: offline) { latest = hit }
                    if !page.more { break }
                    cursor = page.through
                }
                if let latest { return latest }
            }
        }
        return try await chat.matchEarlier(term: term, sessions: sessionsDirectory())
    }
}

extension SidebarChat {
    // Scan the move archive on the generic executor like stored message reads.
    func matchEarlier(term: String, sessions: URL) async throws -> ConversationMatch? {
        try Task.checkCancellation()
        let earlier = try EarlierChat.read(id, connection: connection, sessions: sessions)
        let lines = earlier.flatMap(\.lines)
        for index in lines.indices.reversed() {
            try Task.checkCancellation()
            if let hit = ConversationMatch(text: lines[index].text, term: term, sequence: -Int64(index + 1)) { return hit }
        }
        return nil
    }
}

struct ConversationFilters: Equatable {
    enum Field: String, CaseIterable {
        case all = "All fields"
        case titles = "Titles"
        case messages = "Messages"
        case drafts = "Drafts"
    }

    enum Activity: String, CaseIterable {
        case any = "Any time"
        case today = "Today"
        case week = "Last 7 days"
        case month = "Last 30 days"

        func start(at now: Date) -> Date? {
            let calendar = Calendar.current
            switch self {
            case .any: return nil
            case .today: return calendar.startOfDay(for: now)
            case .week: return calendar.date(byAdding: .day, value: -6, to: calendar.startOfDay(for: now))
            case .month: return calendar.date(byAdding: .day, value: -29, to: calendar.startOfDay(for: now))
            }
        }
    }

    var project: URL?
    var field = Field.all
    var activity = Activity.any
    var unread = false
    var pinned = false
    var archive = false
}

struct ConversationResult: Identifiable, Equatable {
    let id: SidebarChat
    let title: String
    let activity: Date?
    let pinned: Bool
    let hasDraft: Bool
    var unread = false
    var draftPreview: String?
    var match: ConversationMatch?
    var attachmentID: UUID?

    static func duplicateTitles(in results: [Self]) -> Set<SidebarChat> {
        struct Key: Hashable {
            let folder: URL
            let title: String
        }
        let groups = Dictionary(grouping: results) { Key(folder: $0.id.url, title: $0.title) }
        return Set(groups.values.filter { $0.count > 1 }.flatMap { $0.map(\.id) })
    }
}

extension ComposerDraft {
    func match(_ term: String) -> (hit: ConversationMatch, attachmentID: UUID?)? {
        if let hit = ConversationMatch(text: text, term: term) { return (hit, nil) }
        for pin in annotations {
            if let hit = ConversationMatch(text: pin.note, term: term) { return (hit, pin.id) }
            if let text = pin.selection?.replacementText,
               let hit = ConversationMatch(text: text, term: term) { return (hit, pin.id) }
        }
        return nil
    }
}

// Capture only eligible conversations before reading local message pages.
// A session ID can occur in multiple projects or provider connections.
struct ConversationSearchScope: Equatable {
    let term: String
    let filters: ConversationFilters
    let reference: SessionReference?
    let candidates: [ConversationResult]
    let lastMessage: Int64?

    @MainActor
    init(_ model: DesktopModel, query: String, filters: ConversationFilters, now: Date = Date()) {
        let span = DesktopTelemetry.begin(.searchCandidates)
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let reference = filters.field == .all ? SessionReference(term) : nil
        self.reference = reference
        self.term = term
        self.filters = filters
        lastMessage = term.isEmpty ? nil : model.transcript.messages.last?.sequence
        let start = filters.activity.start(at: now)
        var rows: [ConversationResult] = []
        for url in model.sortedProjects where filters.project == nil || filters.project?.path == url.path {
            guard let item = model.projects[url.path] else { continue }
            for row in item.visible(search: "", archive: filters.archive) {
                let pinned = item.pinned.contains(row.id)
                let unread = item.isUnread(row.id, connection: item.connectionKey)
                if filters.unread && !unread { continue }
                if filters.pinned && !pinned { continue }
                if let start, (row.activity ?? .distantPast) < start { continue }
                let chat = SidebarChat(url: url, id: row.id, connection: item.connectionKey)
                if let reference, chat.reference != reference.chat { continue }
                let draft = model.composerDraft(row.id, in: url, connection: chat.connection)
                let hasDraft = draft?.unsent == true
                if filters.field == .drafts && !hasDraft { continue }
                let title = row.name == "New conversation" ? draft?.sidebarTitle ?? "New chat" : row.name
                let searchDraft = reference == nil && hasDraft && !term.isEmpty
                    && (filters.field == .all || filters.field == .drafts)
                let match = searchDraft ? draft?.match(term) : nil
                rows.append(ConversationResult(id: chat, title: title, activity: row.activity,
                                               pinned: pinned, hasDraft: hasDraft, unread: unread,
                                               draftPreview: draft.flatMap { SearchExcerpt.draft($0, title: title) },
                                               match: match?.hit,
                                               attachmentID: match?.attachmentID))
            }
        }
        candidates = rows.sorted { ($0.activity ?? .distantPast) > ($1.activity ?? .distantPast) }
        span?.end([.rows: candidates.count])
    }

    var searchesMessages: Bool {
        reference == nil && !term.isEmpty && (filters.field == .all || filters.field == .messages)
    }

    func results(messages: [SidebarChat: ConversationMatch] = [:]) -> [ConversationResult] {
        if let reference {
            return candidates.map { row in
                var result = row
                if let event = reference.event {
                    result.match = ConversationMatch(text: "Event \(event)", term: "Event", sequence: event)
                }
                return result
            }
        }
        if term.isEmpty { return filters.field == .messages ? [] : candidates }
        return candidates.compactMap { row in
            var result = row
            if searchesMessages && result.match == nil { result.match = messages[row.id] }
            if result.match != nil { return result }
            guard filters.field == .titles || filters.field == .all else { return nil }
            return row.title.localizedStandardContains(term) ? row : nil
        }
    }
}

extension DesktopModel {
    func openSearchResult(_ result: ConversationResult) {
        let chat = result.id
        guard !libraryEditing, !busy, let project = projects[chat.url.path], project.connectionKey == chat.connection,
              project.rows.contains(where: { $0.id == chat.id }), !project.hidden.contains(chat.id),
              project.relocated?.contains(chat.id) != true else { return }
        if chat == activeChat { revealConversation() } else { leaveSearch() }
        messageLocation = result.match?.sequence.map {
            MessageLocation(session: chat.id, sequence: $0, project: chat.url.path)
        }
        attachmentSearch = result.attachmentID.map { (chat, $0) }
        openHistory(chat.url, id: chat.id)
    }

    // Wait for the destination composer, including after a project switch.
    func revealAttachmentMatch() {
        guard let target = attachmentSearch, !connecting else { return }
        attachmentSearch = nil
        guard activeChat == target.chat, annotations.contains(where: { $0.id == target.id }) else { return }
        review.showingDraft = true
        review.attachmentFocus = target.id
    }
}
