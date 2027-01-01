import Foundation
import ImageIO
import RexyClient
import UniformTypeIdentifiers

struct SourceIssue: Identifiable, Sendable {
    enum Kind: String, Sendable {
        case draft = "Unsaved changes"
        case damagedDraft = "Unreadable recovery file"
        case page = "Missing page"
        case image = "Missing image"
        case invalid = "Unreadable page"
        case attachment = "Unreadable image"
        case binding = "Unavailable source"
        case link = "Unresolved link"
        case parent = "Parent unavailable"
        case cycle = "Parent cycle"
    }

    let id = UUID()
    let kind: Kind
    let item: LibraryItem?
    var detail: String
    var file: URL?
    var link: String?
    var name: String {
        if let item, !item.name.isEmpty { return item.name }
        return file?.lastPathComponent ?? kind.rawValue
    }
}

struct LibraryHealth: Sendable {
    var count: Int
    var issues = [SourceIssue]()

    mutating func relationships(_ items: [LibraryItem], base: KnowledgeCollection?) {
        let tree = PageTree(items)
        let context = base.map { " in “\($0.name)”" } ?? " in Library"
        var missing = [String: Int]()
        for index in issues.indices where issues[index].kind == .page {
            if let file = issues[index].file { missing[file.lastPathComponent] = index }
        }
        for row in PageOutline(tree).rows {
            guard let item = tree.pages[row.id] else { continue }
            if row.issue != nil {
                let cycle = item.page?.parent.flatMap { tree.pages[$0] } != nil
                issues.append(SourceIssue(kind: cycle ? .cycle : .parent, item: item,
                                          detail: (cycle ? "Choose a parent outside this branch" :
                                            "Choose a parent or move to the top level") + context + "."))
            }
            for target in (tree.broken[row.id] ?? []).sorted() {
                if let index = missing[target.lowercased()] {
                    issues[index].detail = "Referenced by “\(item.name)”. Restore the original Markdown file from a backup."
                }
                issues.append(SourceIssue(kind: .link, item: item,
                                          detail: "No matching page\(context) for \(target)", link: target))
            }
        }
    }
}

extension LibraryStore {
    /// Resolve only the chosen membership. Missing keys cannot authorize a different saved copy.
    func health(base: UUID?) throws -> LibraryHealth {
        let (group, ids) = try Self.lock.withLock { () -> (KnowledgeCollection?, Set<String>) in
            try prepare()
            guard let base else { return (nil, try keys(in: folder)) }
            guard let group = try collections().first(where: { $0.id == base }) else {
                throw ClientError("This base no longer exists.")
            }
            return (group, Set(group.members.keys))
        }
        var report = LibraryHealth(count: ids.count)
        var items = [LibraryItem]()
        for key in ids.sorted() {
            try Task.checkCancellation()
            try Self.lock.withLock {
                try prepare()
                guard var item = try? binding(key, in: folder), let page = item.page,
                      group?.contains(item) != false else {
                    report.issues.append(SourceIssue(kind: .binding, item: nil,
                        detail: "Cannot verify source \(key.prefix(10)). Check your Library backup."))
                    return
                }
                let url = pages.appendingPathComponent(page.filename)
                var pending: PageRecovery?
                var damaged = false
                if FileManager.default.fileExists(atPath: draftURL(item).path) {
                    do { pending = try recovery(item) }
                    catch { damaged = true }
                }
                defer {
                    if damaged {
                        report.issues.append(SourceIssue(kind: .damagedDraft, item: item,
                            detail: "Check the recovery file for \(page.filename) before editing.", file: draftURL(item)))
                    }
                }
                do {
                    let document = try MarkdownPage(Self.read(url))
                    if let title = document.fields["title"]?.string, !title.contains(where: \.isNewline) {
                        item.name = String(title.prefix(100))
                    }
                    try document.read(into: &item)
                } catch {
                    if let draft = pending {
                        report.issues.append(SourceIssue(kind: .draft, item: draft.original,
                            detail: "The original file is unavailable. You can still save your changes as a copy."))
                    }
                    let missing = Self.absent(url)
                    report.issues.append(SourceIssue(kind: missing ? .page : .invalid, item: item,
                        detail: missing ? "Restore the original Markdown file from a backup." :
                            error.localizedDescription + (item.name.isEmpty ? "" : " · " + page.filename),
                        file: url))
                    return
                }
                items.append(item)
                if pending != nil {
                    report.issues.append(SourceIssue(kind: .draft, item: item, detail: "Review your local changes before saving."))
                }
                if let asset = item.page?.asset {
                    let url = assets.appendingPathComponent(asset)
                    do {
                        try Self.validateImage(Self.read(url, limit: 16 << 20), name: asset)
                    } catch {
                        let missing = Self.absent(url)
                        report.issues.append(SourceIssue(kind: missing ? .image : .attachment, item: item,
                            detail: missing ? "Restore \(asset) from a backup." : error.localizedDescription, file: url))
                    }
                }
            }
        }
        report.relationships(items, base: group)
        return report
    }

    private static func absent(_ url: URL) -> Bool {
        var info = stat()
        return lstat(url.path, &info) == -1 && errno == ENOENT
    }

    private static func validateImage(_ bytes: Data, name: String) throws {
        guard let source = CGImageSourceCreateWithData(bytes as CFData, nil),
              let type = CGImageSourceGetType(source),
              let expected = UTType(filenameExtension: (name as NSString).pathExtension),
              type as String == expected.identifier, CGImageSourceGetCount(source) > 0,
              CGImageSourceGetStatus(source) == .statusComplete else {
            throw ClientError("Check the format and contents of \(name).")
        }
    }

    /// The binding determines the destination. Never write to a path taken from a link or the report.
    func restoreMissing(_ issue: SourceIssue, base: UUID?, from source: URL) throws {
        let bytes = try Self.read(source, limit: issue.kind == .image ? 16 << 20 : FileSnapshot.textLimit + 65_536)
        try Self.lock.withLock {
            try prepare()
            guard let expected = issue.item, var item = try? binding(expected.digest, in: folder),
                  let page = item.page, page.id == expected.page?.id, item.saved == expected.saved else {
                throw ClientError("The original source changed. Check again.")
            }
            if let base {
                guard try collections().contains(where: { $0.id == base && $0.contains(item) }) else {
                    throw ClientError("The source left this base. Check again.")
                }
            }
            let target: URL
            switch issue.kind {
            case .page:
                try MarkdownPage(bytes).read(into: &item)
                target = pages.appendingPathComponent(page.filename)
            case .image:
                let current = try readItem(item.digest, from: folder)
                guard let asset = current.page?.asset, current.page == expected.page,
                      source.lastPathComponent == asset else {
                    throw ClientError("Choose the matching image from the backup’s assets folder.")
                }
                try Self.validateImage(bytes, name: asset)
                target = assets.appendingPathComponent(asset)
            default:
                throw ClientError("Only missing files can be restored.")
            }
            guard Self.absent(target) else { throw ClientError("The file already exists. Check again.") }
            try bytes.write(to: target, options: .withoutOverwriting)
        }
    }
}
