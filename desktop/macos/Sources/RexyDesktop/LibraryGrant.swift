import Foundation
import RexyClient

enum LibraryAccess: String, CaseIterable {
    case excerpts = "Excerpts only"
    case search = "Search pages"
    case edit = "Edit pages"
}

/// A message can lose members but cannot acquire newly enabled sources.
/// Only pages created by this message can be added to its initial scope.
struct LibraryGrant: Sendable {
    let store: LibraryStore
    let message: String
    let write: Bool
    var groups: [KnowledgeCollection]
    let selection: Set<String>?
    let excluded: Set<String>
    let semantic: Bool

    static func failure(_ error: PageError) -> String {
        (try? encode(["error": ["code": error.rawValue, "message": error.message]])) ?? "{}"
    }

    private static func encode(_ result: PageResult) throws -> String {
        let data = try JSONSerialization.data(withJSONObject: result, options: [.sortedKeys, .withoutEscapingSlashes])
        guard data.count <= 32768 else { throw PageError.invalid_structure }
        return String(decoding: data, as: UTF8.self)
    }

    mutating func execute(_ raw: String, writing: Bool, enabled: Set<UUID>, selected: Set<String>?) -> String {
        do {
            guard !writing || write else { throw PageError.unavailable }
            let request = try LibraryOperation.parse(raw, write: writing)
            if writing {
                return try LibraryStore.lock.withLock {
                    try mutate(request, enabled: enabled, selected: selected)
                }
            }
            let allowed = try store.collections().filter { current in
                enabled.contains(current.id) && groups.contains { $0.id == current.id }
            }
            if request.operation == "discover" {
                return try Self.encode(["items": allowed.map { ["id": $0.id.uuidString, "name": $0.name] }])
            }
            guard let group = allowed.first(where: { $0.id == request.base }) else { throw PageError.unavailable }
            let tree = try scope(group, selected: selected)
            let visible = PageTree(tree.pages.values.map { tree.maskHiddenLinks($0) })
            let response = try request.search(group, tree: visible, raw: raw, semantic: semantic)
            // Ranking can take time. Do not retain the store lock during embedding.
            guard try store.collections().contains(group) else { throw PageError.unavailable }
            return try Self.encode(response)
        } catch let error as PageError { return Self.failure(error) }
        catch { return Self.failure(.invalid_structure) }
    }

    private func scope(_ group: KnowledgeCollection, selected: Set<String>?) throws -> PageTree {
        guard let index = groups.firstIndex(where: { $0.id == group.id }) else { throw PageError.unavailable }
        let original = groups[index]
        var remaining = 16 << 20
        let items = try group.members.keys.compactMap { key -> LibraryItem? in
            guard !excluded.contains(key), selection?.contains(key) != false, selected?.contains(key) != false,
                  original.members[key] == group.members[key],
                  let item = store.entry(key), group.contains(item), item.kind != .image else { return nil }
            remaining -= item.text.utf8.count
            guard remaining >= 0 else { throw PageError.invalid_query }
            return item
        }
        let tree = PageTree(items)
        guard tree.pages.count == items.count, !tree.issues.contains("Parent cycle") else {
            throw PageError.invalid_structure
        }
        return tree
    }

    private mutating func mutate(_ request: LibraryOperation, enabled: Set<UUID>, selected: Set<String>?) throws -> String {
        var catalog = try store.collections()
        guard let group = catalog.first(where: { $0.id == request.base }), enabled.contains(group.id),
              let index = groups.firstIndex(where: { $0.id == group.id }) else { throw PageError.unavailable }
        let tree = try scope(group, selected: selected)
        if let parent = request.parent, tree.pages[parent] == nil { throw PageError.unavailable }
        let result: LibraryItem
        if request.operation == "save" {
            guard selected == nil, selection == nil,
                  let position = catalog.firstIndex(where: { $0.id == group.id }),
                  let title = request.title, let body = request.body else { throw PageError.unavailable }
            guard !title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  title.count <= 100, !title.contains(where: \.isNewline) else { throw PageError.invalid_query }
            var note = LibraryItem.note(title, text: body)
            note.page = PageProperties(parent: request.parent, tags: request.tags ?? [],
                                       status: request.status ?? "", description: request.description ?? "")
            result = try store.save(note, image: nil)
            catalog[position].set(result, included: true)
            do { try store.writeCollections(catalog) }
            catch { try store.erase(result); throw error }
            groups[index].set(result, included: true)
        } else {
            guard let page = request.page, let item = tree.pages[page],
                  catalog.filter({ $0.contains(item) }).allSatisfy({ base in
                      enabled.contains(base.id) && groups.contains { $0.id == base.id && $0.contains(item) }
                  }) else { throw PageError.unavailable }
            if request.operation == "move", let old = item.page?.parent, tree.pages[old] == nil {
                throw PageError.unavailable
            }
            result = try request.update(item, in: store)
        }
        return try Self.encode(request.summary(result, tree: tree))
    }
}

private extension LibraryOperation {
    func update(_ item: LibraryItem, in store: LibraryStore) throws -> LibraryItem {
        guard var page = item.page, expected_revision == page.revision else { throw PageError.conflict }
        switch operation {
        case "move": page.parent = parent
        case "edit":
            guard body != nil else { throw PageError.invalid_query }
        case "metadata":
            guard title != nil || tags != nil || status != nil || description != nil else { throw PageError.invalid_query }
            if let tags { page.tags = tags }
            if let status { page.status = status }
            if let description { page.description = description }
        default: throw PageError.invalid_query
        }
        return try store.update(item, title: title ?? item.name, text: body ?? item.text, properties: page)
    }
}

private extension PageTree {
    /// Preserve UTF-8 citation offsets while withholding out-of-scope page links.
    func maskHiddenLinks(_ item: LibraryItem) -> LibraryItem {
        var copy = item
        copy.text = item.text.replacing(#/\[[^\]\n]*\]\((?:\.\/)?([a-fA-F0-9-]{36})\.md(?:#[^)]*)?\)/#) { match in
            if let id = UUID(uuidString: String(match.1)), pages[id] != nil { return String(match.0) }
            return String(repeating: " ", count: match.0.utf8.count)
        }
        return copy
    }
}

extension DesktopModel {
    func serveLibrary(_ request: EventPage.LibraryRequest, chat: SidebarChat, server: Workspace) async throws {
        guard try await server.answerLibrary(request, in: chat.id) else { return }
        var result = LibraryGrant.failure(.unavailable)
        if var grant = libraryGrants[chat], grant.message == request.message, !Task.isCancelled {
            let enabled = enabledCollections(in: chat)
            let selected = selectedSources(in: chat)
            if request.write {
                // Commit and update the grant together, with no suspension after authorization.
                result = grant.execute(request.arguments, writing: true, enabled: enabled, selected: selected)
                libraryGrants[chat] = grant
                libraryRevision = UUID()
                if activeChat == chat { refreshKnowledge() }
            } else {
                let snapshot = grant
                let response = await Task.detached(priority: .userInitiated) {
                    var copy = snapshot
                    return copy.execute(request.arguments, writing: false, enabled: enabled, selected: selected)
                }.value
                if libraryGrants[chat]?.message == request.message, enabledCollections(in: chat) == enabled,
                   selectedSources(in: chat) == selected {
                    result = response
                }
            }
        }
        let accepted = try await server.answerLibrary(request, in: chat.id, result: result)
        if !accepted && request.write { error = "Library confirmation interrupted. Check the page before trying again." }
    }
}
