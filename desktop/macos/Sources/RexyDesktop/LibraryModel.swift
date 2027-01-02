import Foundation
import RexyClient

// Capture the eligible projects on the UI actor. Sorting their chats and
// computing per-chat references need only this immutable snapshot.
struct LibraryHistory: Sendable {
    struct Folder: Sendable {
        let url: URL
        let name: String
        let history: ProjectHistory
        var standalone = false
    }

    let folders: [Folder]

    func origins() -> [LibraryOrigin] {
        var result = [LibraryOrigin]()
        for folder in folders {
            let history = folder.history
            for row in history.visible(search: "", archive: false) where !history.isIncoming(row.id) {
                let chat = SidebarChat(url: folder.url, id: row.id, connection: history.connectionKey)
                result.append(LibraryOrigin(chat: chat, project: folder.name, title: row.name, activity: row.activity, standalone: folder.standalone))
            }
        }
        return result.sorted { ($0.activity ?? .distantPast) > ($1.activity ?? .distantPast) }
    }

    func index() async throws -> (ordered: [LibraryOrigin], lookup: [String: LibraryOrigin]) {
        try Task.checkCancellation()
        let ordered = origins()
        var lookup = [String: LibraryOrigin]()
        for source in ordered {
            try Task.checkCancellation()
            let reference = source.chat.reference
            if lookup[reference] == nil { lookup[reference] = source }
        }
        return (ordered, lookup)
    }
}

extension DesktopModel {
    func libraryStore() throws -> LibraryStore {
        LibraryStore(sessions: try sessionsDirectory(), connection: connectionKey)
    }

    func libraryHistory() -> LibraryHistory {
        let folders: [LibraryHistory.Folder] = sortedProjects.compactMap { url in
            guard let history = projects[url.path], history.connectionKey == connectionKey,
                  history.localOnly != true else { return nil }
            return .init(url: url, name: isChats(url) ? "No project" : projectLabel(url), history: history, standalone: isChats(url))
        }
        return LibraryHistory(folders: folders)
    }

    func libraryOrigins() -> [LibraryOrigin] {
        libraryHistory().origins()
    }

    func libraryItems(_ source: LibraryOrigin) async throws -> [LibraryItem] {
        try await source.items(binary: serverURL(), sessions: sessionsDirectory())
    }

    // Reuse Library eligibility and extraction. A change of query never restarts discovery.
    func discoverLinks(_ sources: [LibraryOrigin], publish: ([LibraryItem]) async -> Void) async
        -> (items: [LibraryItem], incomplete: Bool) {
        let scan = DesktopTelemetry.begin(.libraryLinks)
        var items = [LibraryItem]()
        var incomplete = false
        defer { scan?.finish(failed: incomplete, rows: items.count) }
        var published = 0
        var next = ContinuousClock.now
        for source in sources {
            if Task.isCancelled { break }
            do {
                items += try await libraryItems(source)
                if Task.isCancelled { break }
                if items.count > published, ContinuousClock.now >= next {
                    await publish(items)
                    published = items.count
                    next = .now + .milliseconds(200)
                }
            } catch { incomplete = true }
        }
        return (items, incomplete)
    }

    func storedImage(_ chat: SidebarChat, sequence: Int64, index: Int) async throws -> String {
        let images = try await StoredMessages.images(binary: serverURL(), sessions: sessionsDirectory(),
                                                     project: chat.url, connection: chat.connection,
                                                     id: chat.id, sequence: sequence)
        guard images.indices.contains(index) else { throw ClientError("This image is unavailable.") }
        return images[index]
    }

    func saveReply(_ sequence: Int64, kind: LibraryItem.Kind = .reply, part: Int = 0,
                   name: String? = nil, source: String? = nil) {
        guard let chat = activeChat, let text = transcript.messages.first(where: {
            $0.sequence == sequence && $0.kind == "assistant"
        })?.text else { return }
        let origin = LibraryOrigin(chat: chat, project: projectName, title: title, standalone: !hasProject)
        if kind == .section {
            let sections = LibraryPassages(text).sections
            guard sections.indices.contains(part) else { return }
            let section = sections[part]
            librarySave = origin.item(sequence, kind, section.name, section.text, part: part)
        } else {
            librarySave = origin.item(sequence, kind, name ?? title, source ?? text, part: part)
        }
    }

    func revealLibrarySource(_ item: LibraryItem) {
        guard let source = libraryOrigins().first(where: { $0.chat.reference == item.origin }) else {
            error = "The original conversation is no longer available."
            return
        }
        let hit = ConversationMatch(text: "Event \(item.sequence)", term: "Event", sequence: item.sequence)
        openSearchResult(ConversationResult(id: source.chat, title: source.title, activity: nil, pinned: false,
                                            hasDraft: false, match: hit))
    }
}

private extension LibraryOrigin {
    func items(binary: URL, sessions: URL) async throws -> [LibraryItem] {
        try Task.checkCancellation()
        let prior = try EarlierChat.read(chat.id, connection: chat.connection, sessions: sessions)
        var cursor: Int64 = 0
        var batches = [[LibraryItem]]()
        while true {
            try Task.checkCancellation()
            let page = try await StoredMessages.read(binary: binary, sessions: sessions,
                                                     project: chat.url, connection: chat.connection,
                                                     id: chat.id, after: cursor, library: true)
            for event in page.events {
                let items = linked(event, previous: prior)
                if !items.isEmpty { batches.append(items) }
            }
            if !page.more { return batches.reversed().flatMap { $0 } }
            cursor = page.through
        }
    }
}
