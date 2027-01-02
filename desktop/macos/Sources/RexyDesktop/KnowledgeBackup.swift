import CryptoKit
import Foundation
import RexyClient
import Yams

extension LibraryStore {
    private static func membershipHash(_ ids: Set<UUID>) -> String {
        let list = ids.map(\.uuidString).sorted().joined(separator: "\n")
        return SHA256.hash(data: Data(list.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    /// Copy only the selected base. Never copy a Library directory or follow Markdown links.
    func backup(_ base: KnowledgeCollection, to destination: URL) throws {
        try Self.lock.withLock {
            guard try collections().contains(base) else { throw ClientError("Refresh Library before backing up.") }
            let files = FileManager.default
            guard !files.fileExists(atPath: destination.path) else { throw ClientError("Choose a new backup folder.") }
            let stage = destination.deletingLastPathComponent().appendingPathComponent(".backup-" + UUID().uuidString)
            try files.createDirectory(at: stage, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
            defer { try? files.removeItem(at: stage) }
            let media = stage.appendingPathComponent("assets")
            try files.createDirectory(at: media, withIntermediateDirectories: false)
            var items = [LibraryItem]()
            for key in base.members.keys {
                try Task.checkCancellation()
                let item = try readItem(key, from: folder)
                guard base.contains(item), let page = item.page else { throw ClientError("Source changed during backup.") }
                let data = try Self.read(pages.appendingPathComponent(page.filename))
                guard try MarkdownPage(data).revision == page.revision else { throw ClientError("Page changed during backup.") }
                try data.write(to: stage.appendingPathComponent(page.filename), options: .withoutOverwriting)
                if let asset = page.asset {
                    let bytes = try Self.read(assets.appendingPathComponent(asset), limit: 16 << 20)
                    try bytes.write(to: media.appendingPathComponent(asset), options: .withoutOverwriting)
                }
                items.append(item)
            }
            let ids = Set(items.compactMap(\.page?.id))
            var header: Node = ["format": "knowledge-v1", "title": Node(base.name, .implicit, .doubleQuoted),
                                "membership": Node(Self.membershipHash(ids))]
            let tree = PageTree(items)
            let ordered = PageOutline(tree, order: base.pageOrder).rows
            if base.pageOrder != nil {
                header["page_order"] = Node(ordered.map { Node($0.id.uuidString.lowercased()) })
            }
            let rows = ordered.compactMap { tree.pages[$0.id] }.compactMap { item -> String? in
                guard let id = item.page?.id, let link = item.pageLink else { return nil }
                let trail = tree.ancestors(id).compactMap(\.pageLink) + [link]
                return "- " + trail.joined(separator: " / ")
            }
            let yaml = try serialize(node: header, allowUnicode: true)
            let index = "---\n" + yaml + "---\n# " + base.name + "\n\n" + rows.joined(separator: "\n") + "\n"
            guard index.utf8.count <= 16 << 20 else { throw ClientError("The page index exceeds 16 MiB.") }
            try Data(index.utf8).write(to: stage.appendingPathComponent("index.md"))
            try files.moveItem(at: stage, to: destination)
        }
    }

    /// New bases have no chat grants. Reuse an existing page only for an identical revision.
    func restore(from directory: URL) throws -> KnowledgeCollection {
        try Self.lock.withLock {
            try Self.checkDirectory(directory)
            let index = try MarkdownPage(Self.read(directory.appendingPathComponent("index.md"), limit: 16 << 20))
            guard index.fields["format"]?.string == "knowledge-v1", let title = index.fields["title"]?.string else {
                throw ClientError("Choose a knowledge base backup with index.md.")
            }
            let groups = try collections()
            var group = KnowledgeCollection(name: title)
            var suffix = 2
            while groups.contains(where: { $0.name.lowercased() == group.name.lowercased() }) {
                group.name = String(title.prefix(55)) + " (\(suffix))"
                suffix += 1
            }
            let filenames = try FileManager.default.contentsOfDirectory(atPath: directory.path)
                .filter { $0 != "index.md" && $0.lowercased().hasSuffix(".md") }
            let ids = Set(filenames.compactMap { UUID(uuidString: String($0.dropLast(3))) })
            guard ids.count == filenames.count, Self.membershipHash(ids) == index.fields["membership"]?.string else {
                throw ClientError("Missing or duplicate pages. Check the backup against index.md.")
            }
            if let field = index.fields["page_order"] {
                guard let order = field.sequence else { throw ClientError("Check the page order in index.md.") }
                let restored = order.compactMap { node in node.string.flatMap(UUID.init(uuidString:)) }
                guard restored.count == order.count, restored.count == ids.count, Set(restored) == ids else {
                    throw ClientError("Check the page order in index.md.")
                }
                group.pageOrder = restored
            }
            var existing = [UUID: LibraryItem]()
            for item in try entries().items {
                if let id = item.page?.id { existing[id] = item }
            }
            var inserted = [LibraryItem]()
            do {
                for id in ids {
                    try Task.checkCancellation()
                    let path = directory.appendingPathComponent(id.uuidString.lowercased() + ".md")
                    let source = try MarkdownPage(Self.read(path))
                    let type = source.fields["rexy_kind"]?.string ?? LibraryItem.Kind.document.rawValue
                    guard let kind = LibraryItem.Kind(rawValue: type) else {
                        throw ClientError("Unsupported backup page type.")
                    }
                    var copy = LibraryItem(origin: (kind == .document ? "local-note/" : "import/") + UUID().uuidString,
                                           sequence: 0, part: 0, kind: kind, project: "No project",
                                           conversation: "Library", name: "Restored", text: "")
                    try source.read(into: &copy, importing: true)
                    guard source.fields["title"] != nil, copy.page?.id == id else { throw ClientError("Incorrect or duplicate page ID in \(path.lastPathComponent).") }
                    let image = try copy.page?.asset.map { try imageDataURL($0, in: directory.appendingPathComponent("assets")) }
                    if let prior = existing[id] {
                        guard prior.page == copy.page, prior.kind == copy.kind,
                              try image == (prior.kind == .image ? self.image(prior) : nil) else {
                            throw ClientError("A different revision of \(prior.name) already exists. No pages replaced.")
                        }
                        group.set(prior, included: true)
                    } else {
                        copy.saved = Date()
                        let saved = try insert(copy, image: image, source: source, in: folder, restoring: true)
                        inserted.append(saved)
                        group.set(saved, included: true)
                    }
                }
                try writeCollections(groups + [group])
                return group
            } catch {
                for item in inserted { try? erase(item) }
                throw error
            }
        }
    }
}
