import CryptoKit
import Foundation
import RexyClient

/// A locator is local to one chat and one sent row. Titles and model output cannot create links.
struct LibraryCitation: Codable, Equatable, Sendable {
    let row: Int
    let base: UUID
    let digest: String
    let saved: Date
    let page: UUID
    let revision: String
    let offset: Int
    private let fingerprint: Data

    init?(_ match: KnowledgeIndex.Match, row: Int, groups: [KnowledgeCollection]) {
        guard match.citation == nil, let saved = match.item.saved, let page = match.item.page,
              let offset = match.offset, let group = groups.first(where: {
                  $0.name == match.collection && $0.contains(match.item)
              }) else { return nil }
        self.row = row
        base = group.id
        digest = match.item.digest
        self.saved = saved
        self.page = page.id
        revision = page.revision
        self.offset = offset
        fingerprint = Self.hash([match.collection, match.item.name, match.excerpt])
    }

    private static func hash(_ fields: [String]) -> Data {
        Data(SHA256.hash(data: (try? JSONEncoder().encode(fields)) ?? Data()))
    }

    func matches(_ source: KnowledgeIndex.Source) -> Bool {
        fingerprint == Self.hash([source.collection, source.name, source.text])
    }

    func identifies(_ item: LibraryItem) -> Bool {
        item.digest == digest && item.saved == saved && item.page?.id == page
    }

    func resolve(in store: LibraryStore) throws -> LibraryItem {
        try LibraryStore.lock.withLock {
            guard let item = store.entry(digest), identifies(item),
                  try store.collections().contains(where: { $0.id == base && $0.contains(item) }) else {
                throw ClientError("This page is no longer available in the original base.")
            }
            return item
        }
    }

    func highlight(in item: LibraryItem, excerpt: String) -> NSRange? {
        guard identifies(item), !excerpt.isEmpty else { return nil }
        let body = item.text
        if item.page?.revision == revision {
            guard offset >= 0, let index = body.utf8.index(body.startIndex, offsetBy: offset, limitedBy: body.endIndex),
                  let start = index.samePosition(in: body),
                  let range = body.range(of: excerpt, options: [.literal, .anchored], range: start..<body.endIndex)
            else { return nil }
            return NSRange(range, in: body)
        }
        guard let range = body.range(of: excerpt, options: .literal),
              range == body.range(of: excerpt, options: [.literal, .backwards]) else { return nil }
        return NSRange(range, in: body)
    }
}

struct LibraryReceipt: Identifiable {
    let id = UUID()
    let reply: String
    let base: UUID?
    let appended: Bool
    let name: String
    private let digest: String
    private let saved: Date?
    private let page: UUID?

    init(reply: String, item: LibraryItem, base: UUID?, appended: Bool) {
        self.reply = reply
        self.base = base
        self.appended = appended
        name = item.name
        digest = item.digest
        saved = item.saved
        page = item.page?.id
    }

    func matches(_ item: LibraryItem) -> Bool {
        item.digest == digest && item.saved == saved && item.page?.id == page
    }

    func resolve(in store: LibraryStore) -> LibraryItem? {
        guard let item = store.entry(digest), matches(item) else { return nil }
        if let base {
            guard let groups = try? store.collections(),
                  groups.contains(where: { $0.id == base && $0.contains(item) }) else { return nil }
        }
        return item
    }
}

struct LibraryPassage {
    let citation: LibraryCitation
    let excerpt: String
}

extension DesktopModel {
    var includedPages: [LibraryCitation] {
        guard let groups = knowledge.index?.groups else { return [] }
        return includedMatches.enumerated().compactMap { row, match in
            LibraryCitation(match, row: row, groups: groups)
        }
    }

    func savePages(_ pages: [LibraryCitation], message: String, chat: SidebarChat) {
        guard !pages.isEmpty, let data = try? JSONEncoder().encode(pages) else { return }
        let key = knowledgeKey(chat) + ".pages"
        var messages = historyDefaults.dictionary(forKey: key) ?? [:]
        messages[message] = data
        historyDefaults.set(messages, forKey: key)
    }

    func sentPages(_ message: String?) -> [LibraryCitation] {
        guard let message, let chat = activeChat,
              let data = historyDefaults.dictionary(forKey: knowledgeKey(chat) + ".pages")?[message] as? Data,
              let pages = try? JSONDecoder().decode([LibraryCitation].self, from: data) else { return [] }
        return pages
    }

    func openLibraryPage(_ item: LibraryItem, base: UUID?, passage: LibraryPassage? = nil) {
        guard !libraryEditing else { return }
        if libraryLocation.connection != connectionKey { libraryLocation = LibraryLocation(connection: connectionKey) }
        let location = libraryLocation
        if location.adding || location.page == .project || (location.base ?? location.filters.filter) != base ||
            (base == nil && location.page != .all) {
            location.visit(base == nil ? .all : .bases, base: base)
        }
        location.follow(item)
        location.documentBase = base
        location.passage = passage
        location.reveal = UUID()
        showingLibrary = true
        libraryRevision = UUID()
    }
}
