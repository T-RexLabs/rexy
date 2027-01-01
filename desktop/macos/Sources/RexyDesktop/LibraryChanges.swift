import Foundation
import RexyClient

/// A change refers to the copies and memberships the user actually saw.
struct LibraryChange: Identifiable, Sendable {
    enum Action: String, Sendable {
        case edit = "Edit", rename = "Rename", create = "New note", child = "Add subpage", duplicate = "Duplicate as note"
        case save = "Save to Library", add = "Add to base", move = "Move to base"
        case remove = "Remove from base", delete = "Delete from Library"
    }

    let id = UUID()
    let action: Action
    let items: [LibraryItem]
    let source: KnowledgeCollection?
    let groups: [KnowledgeCollection]
    var destination: UUID?
    var title = ""
    var newBase: KnowledgeCollection?

    var createsNote: Bool { [.create, .child, .duplicate].contains(action) }
    var needsTitle: Bool { createsNote || action == .rename }
    var needsBase: Bool { action == .add || action == .move }
    var linked: [LibraryItem] { items.filter { $0.saved == nil } }

    var affectedBases: [String] {
        groups.filter { group in items.contains(where: group.contains) }.map(\.name)
    }

    func remainingChildren(in saved: [LibraryItem]) -> Int {
        let pages = Set(items.compactMap { $0.page?.id })
        return saved.filter { item in
            guard let page = item.page, let parent = page.parent, pages.contains(parent),
                  !pages.contains(page.id) else { return false }
            return action == .delete || source?.contains(item) == true
        }.count
    }

    var validTitle: Bool {
        let name = title.trimmingCharacters(in: .whitespacesAndNewlines)
        return !name.isEmpty && name.count <= 100 && !name.contains(where: \.isNewline)
    }

    func note() throws -> LibraryItem {
        let name = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard validTitle else {
            throw ClientError("Use a title of 1–100 characters.")
        }
        let original = items.first
        var item = LibraryItem.note(name)
        if action == .duplicate, let original {
            item.text = original.text
            item.page = PageProperties(tags: original.page?.tags ?? [], status: original.page?.status ?? "",
                                       description: original.page?.description ?? "")
        } else if action == .child, let parent = original?.page {
            item.page = PageProperties(parent: parent.id)
        }
        return item
    }
}

struct LibraryChangeResult: Sendable {
    var saved = [LibraryItem]()
    var groups: [KnowledgeCollection]
    var failures = [String]()
}

extension LibraryStore {
    /// Validate every selected revision before changing any membership. Publish moves in one catalog write.
    func apply(_ change: LibraryChange, images: [String: String] = [:]) throws -> LibraryChangeResult {
        try Self.lock.withLock {
            let action = change.action
            var groups = try collections()
            guard action != .edit, groups == change.groups, action == .create || !change.items.isEmpty,
                  Set(change.items.map(\.id)).count == change.items.count else {
                throw ClientError("Library changed. Refresh and select the items again.")
            }
            if let newBase = change.newBase, change.destination == newBase.id {
                groups.append(newBase)
            }
            let target = groups.firstIndex { $0.id == change.destination }
            let source = groups.firstIndex { $0.id == change.source?.id }
            if target == nil && (change.needsBase || change.destination != nil || action == .child) {
                throw ClientError("Choose a knowledge base.")
            }
            if action == .move || action == .remove || action == .child {
                guard let source, change.items.allSatisfy(groups[source].contains),
                      action == .child ? target == source : target != source else {
                    throw ClientError("Check the source and destination bases.")
                }
            }
            try validateCopies(change)

            var result = LibraryChangeResult(groups: groups)
            if action == .rename, let item = change.items.first {
                result.saved = [try update(item, title: change.title, text: item.text)]
                return result
            }
            if action == .delete {
                return try deleteCopies(change.items, groups: groups)
            }

            do {
                var members = change.items.filter { $0.saved != nil }
                if change.createsNote {
                    result.saved = [try save(change.note(), image: nil)]
                    members = []
                } else {
                    for item in change.linked {
                        result.saved.append(try save(item, image: images[item.id]))
                    }
                }
                if let target {
                    for item in members + result.saved { groups[target].set(item, included: true) }
                }
                if let source, [.move, .remove].contains(action) {
                    for item in members { groups[source].set(item, included: false) }
                }
                if groups != change.groups { try writeCollections(groups) }
                result.groups = groups
                return result
            } catch {
                for item in result.saved where entry(item.digest)?.page == item.page { try erase(item) }
                throw error
            }
        }
    }

    private func validateCopies(_ change: LibraryChange) throws {
        for item in change.items {
            if item.saved == nil {
                guard [.save, .add].contains(change.action), entry(item.digest) == nil else {
                    throw ClientError("Select saved copies or refresh Library.")
                }
            } else {
                if change.action == .delete, FileManager.default.fileExists(atPath: draftURL(item).path) {
                    throw ClientError("“\(item.name)” has unsaved changes. Review them in Source health before deleting.")
                }
                if change.action == .delete, let asset = item.page?.asset {
                    let info = try? assets.appendingPathComponent(asset)
                        .resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey])
                    guard info?.isRegularFile == true, info?.isSymbolicLink == false else {
                        throw ClientError("Check the missing or invalid image for “\(item.name)” before deleting.")
                    }
                }
                guard let current = entry(item.digest), current.saved == item.saved, current.page == item.page else {
                    throw ClientError("“\(item.name)” changed. Refresh Library before trying again.")
                }
            }
        }
    }

    private func deleteCopies(_ items: [LibraryItem], groups: [KnowledgeCollection]) throws -> LibraryChangeResult {
        var result = LibraryChangeResult(groups: groups)
        for item in items {
            for index in result.groups.indices { result.groups[index].set(item, included: false) }
        }
        if result.groups != groups { try writeCollections(result.groups) }
        let detached = result.groups
        for item in items {
            do {
                try erase(item)
            } catch {
                result.failures.append(item.name + " — " + error.localizedDescription)
                if entry(item.digest)?.page == item.page {
                    for index in groups.indices where groups[index].contains(item) {
                        result.groups[index].set(item, included: true)
                        if let order = groups[index].pageOrder {
                            let retained = Set(result.groups[index].pageOrder ?? []).union([item.page?.id].compactMap { $0 })
                            result.groups[index].pageOrder = order.filter(retained.contains)
                        }
                    }
                }
            }
        }
        if result.groups != detached { try writeCollections(result.groups) }
        return result
    }

    /// File decoding happens off the UI thread, outside the catalog lock.
    func importFiles(_ urls: [URL], into base: KnowledgeCollection?,
                     groups: [KnowledgeCollection]) throws -> LibraryChangeResult {
        guard base == nil || groups.contains(where: { $0 == base }) else {
            throw ClientError("The destination changed. Refresh Library before importing.")
        }
        var result = LibraryChangeResult(groups: groups)
        for url in urls {
            do {
                let snapshot = try FileSnapshot.read(url, imagesAllowed: true)
                try Self.lock.withLock {
                    guard try collections() == result.groups else { throw ClientError("Refresh Library and try again.") }
                    let item = try importFile(snapshot)
                    result.saved.append(item)
                    if let base, let index = result.groups.firstIndex(where: { $0.id == base.id }) {
                        var next = result.groups
                        next[index].set(item, included: true)
                        do { try writeCollections(next) }
                        catch { throw ClientError("Saved to Library only. " + error.localizedDescription) }
                        result.groups = next
                    }
                }
            } catch {
                result.failures.append(url.lastPathComponent + " — " + error.localizedDescription)
            }
        }
        return result
    }
}
