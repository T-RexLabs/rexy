import Foundation
import RexyClient

/// Keep recovery data with the private binding, outside portable pages and chat retrieval.
struct PageRecovery: Codable, Sendable {
    let original: LibraryItem
    let draft: PageDraft
    var interrupted: Bool?

    func canResume(_ current: LibraryItem) -> Bool {
        interrupted == true && original.id == current.id
            && original.page == current.page && original.saved == current.saved
    }
}

extension LibraryStore {
    func draftURL(_ item: LibraryItem) -> URL {
        directory(item).appendingPathComponent("failed-save.json")
    }

    private func verifyDraftOwner(_ item: LibraryItem) throws {
        try prepare()
        let current = try binding(item.digest, in: folder)
        guard current.saved == item.saved, let page = item.page, current.page?.id == page.id else {
            throw ClientError("The original page is no longer available.")
        }
    }

    func checkpoint(_ item: LibraryItem, draft: PageDraft, interrupted: Bool = false) throws {
        try Self.lock.withLock {
            try verifyDraftOwner(item)
            try Task.checkCancellation()
            let data = try JSONEncoder().encode(PageRecovery(original: item, draft: draft, interrupted: interrupted))
            guard data.count <= 16 << 20 else { throw ClientError("The recovery file is too large to keep locally.") }
            try data.write(to: draftURL(item), options: .atomic)
        }
    }

    func recovery(_ item: LibraryItem) throws -> PageRecovery? {
        try Self.lock.withLock {
            try verifyDraftOwner(item)
            let url = draftURL(item)
            guard FileManager.default.fileExists(atPath: url.path) else { return nil }
            let data = try Self.read(url, limit: 16 << 20)
            let record = try JSONDecoder().decode(PageRecovery.self, from: data)
            guard record.original.id == item.id, record.original.saved == item.saved,
                  record.original.page?.id == item.page?.id, record.draft.page.id == item.page?.id else {
                throw ClientError("The recovery file belongs to another page.")
            }
            return record
        }
    }

    func clearRecovery(_ item: LibraryItem) throws {
        try Self.lock.withLock {
            try verifyDraftOwner(item)
            let url = draftURL(item)
            if FileManager.default.fileExists(atPath: url.path) { try FileManager.default.removeItem(at: url) }
        }
    }
}

/// Keep disk changes unless the writer also touched that field. Never mix overlapping text silently.
struct PageMerge {
    enum Field: String, CaseIterable, Identifiable {
        case title = "Title", body = "Text", tags = "Tags", status = "Status"
        case description = "Description", parent = "Parent"
        var id: String { rawValue }
    }

    let latest: LibraryItem
    let local: PageDraft
    let disk: PageDraft
    var result: PageDraft
    private(set) var conflicts = [Field]()

    init(original: LibraryItem, draft: PageDraft, latest: LibraryItem) throws {
        guard let before = original.page, let after = latest.page, before.id == after.id,
              original.id == latest.id, original.saved == latest.saved, draft.page.id == before.id else {
            throw ClientError("This page was removed or replaced. Save a copy instead.")
        }
        self.latest = latest
        local = draft
        disk = PageDraft(latest, page: after)
        result = disk

        func pick<T: Equatable>(_ field: Field, _ base: T, _ mine: T, _ theirs: T) -> T {
            if mine == base { return theirs }
            if theirs != base && theirs != mine { conflicts.append(field) }
            return mine
        }
        result.title = pick(.title, original.name, draft.title, latest.name)
        result.page.parent = pick(.parent, before.parent, draft.page.parent, after.parent)
        result.page.status = pick(.status, before.status, draft.page.status, after.status)
        result.page.description = pick(.description, before.description, draft.page.description, after.description)
        if draft.properties.tags != before.tags {
            if after.tags != before.tags && after.tags != draft.properties.tags { conflicts.append(.tags) }
            result.tags = draft.tags
            result.page.tags = draft.properties.tags
        }
        if let combined = Self.combine(original.text, draft.text, latest.text) {
            result.text = combined
        } else {
            conflicts.append(.body)
            result.text = draft.text
        }
    }

    mutating func choose(_ field: Field, from source: PageDraft) {
        switch field {
        case .title: result.title = source.title
        case .body: result.text = source.text
        case .tags:
            result.tags = source.tags
            result.page.tags = source.properties.tags
        case .parent: result.page.parent = source.page.parent
        case .status: result.page.status = source.page.status
        case .description: result.page.description = source.page.description
        }
    }

    /// Combine one continuous run of changed lines per side. Ambiguous boundaries need review.
    static func combine(_ base: String, _ mine: String, _ theirs: String) -> String? {
        if mine.utf8.elementsEqual(base.utf8) { return theirs }
        if theirs.utf8.elementsEqual(base.utf8) || mine.utf8.elementsEqual(theirs.utf8) { return mine }
        guard [base, mine, theirs].allSatisfy({ $0.utf8.count <= FileSnapshot.textLimit }) else { return nil }
        // Avoid allocating an array per line for pathological, newline-heavy pages.
        guard [base, mine, theirs].allSatisfy({ $0.utf8.lazy.filter { $0 == 10 }.prefix(50_001).count <= 50_000 })
        else { return nil }
        let lines = base.utf8.split(separator: 10, omittingEmptySubsequences: false)
        func change(_ text: String) -> (range: Range<Int>, replacement: [String.UTF8View.SubSequence]) {
            let other = text.utf8.split(separator: 10, omittingEmptySubsequences: false)
            let limit = min(lines.count, other.count)
            var start = 0
            while start < limit && lines[start].elementsEqual(other[start]) { start += 1 }
            var end = 0
            while start + end < limit && lines[lines.count - end - 1].elementsEqual(other[other.count - end - 1]) {
                end += 1
            }
            return (start..<(lines.count - end), Array(other[start..<(other.count - end)]))
        }
        let edits = [change(mine), change(theirs)].sorted { $0.range.lowerBound < $1.range.lowerBound }
        guard edits[0].range.upperBound <= edits[1].range.lowerBound,
              edits[0].range.lowerBound != edits[1].range.lowerBound else { return nil }
        var merged = lines
        for edit in edits.reversed() { merged.replaceSubrange(edit.range, with: edit.replacement) }
        return String(decoding: Array(merged.joined(separator: [10])), as: UTF8.self)
    }
}
