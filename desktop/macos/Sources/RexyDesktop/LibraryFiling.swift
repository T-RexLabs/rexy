import Foundation
import RexyClient

/// Capture the same target, memberships and revision that were visible in the picker.
struct LibraryFiling: Sendable {
    let groups: [KnowledgeCollection]
    let base: UUID?
    var target: LibraryItem?
    var append = false
    var existing: LibraryItem?

    func file(_ item: LibraryItem, in store: LibraryStore, image: String? = nil) throws -> LibraryItem {
        try LibraryStore.lock.withLock {
            let group = groups.first { $0.id == base }
            guard try store.collections() == groups, base == nil || group != nil else {
                throw ClientError("The bases changed. Reopen Save to choose again.")
            }
            if let target {
                guard let page = target.page, group?.contains(target) == true,
                      let current = store.entry(target.digest), current.saved == target.saved,
                      current.page == page else {
                    throw ClientError("That page changed. Reopen Save to review it.")
                }
            }
            if append {
                guard let target, target.acceptsAppend, item.kind != .image else {
                    throw ClientError("Choose a text page to append to.")
                }
                let block = item.appendBlock
                guard !block.isEmpty else { throw ClientError("There is no content to append.") }
                guard target.text != block, !target.text.hasSuffix("\n\n" + block) else {
                    throw ClientError("This content is already at the end of the page.")
                }
                let separator = target.text.isEmpty ? "" : "\n\n"
                return try store.update(target, title: target.name, text: target.text + separator + block)
            }
            if let existing {
                guard existing.id == item.id, target == nil, let group, !group.contains(existing) else {
                    throw ClientError("That copy is already saved.")
                }
                _ = try store.apply(LibraryChange(action: .add, items: [existing], source: nil,
                                                  groups: groups, destination: base))
                return existing
            }
            var copy = item
            copy.page = PageProperties(parent: target?.page?.id)
            let result = try store.apply(LibraryChange(action: .save, items: [copy], source: nil,
                                                       groups: groups, destination: base), images: image.map { [copy.id: $0] } ?? [:])
            guard let saved = result.saved.first else { throw ClientError("Could not save this response.") }
            return saved
        }
    }
}

extension LibraryItem {
    var acceptsAppend: Bool { [.document, .reply, .section].contains(kind) && page != nil }

    fileprivate var appendBlock: String {
        guard kind == .code else { return text }
        var longest = 2
        var run = 0
        for byte in text.utf8 {
            run = byte == 96 ? run + 1 : 0
            longest = max(longest, run)
        }
        let fence = String(repeating: "\u{60}", count: longest + 1)
        return fence + "\n" + text + (text.hasSuffix("\n") ? "" : "\n") + fence
    }
}
