import XCTest
@testable import RexyDesktop

final class PortableKnowledgeTests: XCTestCase {
    let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    var store: LibraryStore { LibraryStore(sessions: root, connection: "test") }

    override func tearDownWithError() throws {
        if FileManager.default.fileExists(atPath: root.path) { try FileManager.default.removeItem(at: root) }
    }

    private func note(_ name: String, _ text: String, parent: RexyDesktop.LibraryItem? = nil) throws -> RexyDesktop.LibraryItem {
        var item = RexyDesktop.LibraryItem.note(name, text: text)
        item.page = PageProperties(parent: parent?.page?.id)
        return try store.save(item, image: nil)
    }

    func testInterruptedMigrationAndSharedMembership() throws {
        let files = FileManager.default
        var item = RexyDesktop.LibraryItem.note("A: title", text: "an earlier body")
        item.saved = Date()
        let dir = store.legacy.appendingPathComponent(item.digest)
        try files.createDirectory(at: dir, withIntermediateDirectories: true)
        try files.createDirectory(at: store.legacy.appendingPathComponent(".migration-orphan"), withIntermediateDirectories: true)
        let path = dir.appendingPathComponent("item.json")
        let bytes = try JSONEncoder().encode(item)
        try bytes.write(to: path)
        var a = KnowledgeCollection(name: "One")
        var b = KnowledgeCollection(name: "Two")
        a.set(item, included: true)
        b.set(item, included: true)
        let catalog = store.legacy.appendingPathComponent("collections.json")
        try JSONEncoder().encode([a, b]).write(to: catalog)
        try Data("bad".utf8).write(to: path)
        XCTAssertThrowsError(try store.entries())
        XCTAssertFalse(files.fileExists(atPath: store.folder.path))
        try bytes.write(to: path)
        let first = try XCTUnwrap(store.entries().items.first)
        XCTAssertEqual(first.text, item.text)
        XCTAssertEqual(first.locator, item.locator)
        let next = try store.update(first, title: "Current", text: "edited")
        XCTAssertTrue(try store.collections().allSatisfy { $0.contains(next) })
        XCTAssertEqual(try Data(contentsOf: path), bytes)
        XCTAssertEqual(try store.entries().items.first?.page, next.page)
    }

    func testExternalChangesAndUnknownFields() throws {
        let raw = "---\r\ntitle: Café\r\ntags: [aa, bb]\r\ncustom:\r\n  table: [1, 2]\r\n---\r\nBody\r\n"
        let file = try FileSnapshot("source.md", kind: "Text", parts: [DocumentPart("Text", raw)])
        let item = try store.importFile(file)
        XCTAssertEqual(item.name, "Café")
        XCTAssertEqual(item.text, "Body\r\n")
        XCTAssertEqual(item.page?.tags, ["aa", "bb"])
        let url = store.pages.appendingPathComponent(try XCTUnwrap(item.page?.filename))
        var bytes = try Data(contentsOf: url)
        bytes.append(Data("External".utf8))
        try bytes.write(to: url)
        XCTAssertThrowsError(try store.update(item, title: "Lost", text: "Stale"))
        XCTAssertThrowsError(try store.delete(item))
        let changed = try XCTUnwrap(store.entry(item.digest))
        XCTAssertTrue(changed.text.hasSuffix("External"))
        let updated = try store.update(changed, title: "New", text: changed.text)
        XCTAssertTrue(try String(contentsOf: url, encoding: .utf8).contains("table"))
        let malformed = Data("---\ntitle: [\n---\nBody".utf8)
        try malformed.write(to: url)
        XCTAssertTrue(try store.entries().incomplete)
        XCTAssertThrowsError(try store.update(updated, title: "Stale", text: "Lost"))
        XCTAssertEqual(try Data(contentsOf: url), malformed)
        let plain = try FileSnapshot("plain.md", kind: "Text", parts: [DocumentPart("Text", "# Hello\n")])
        XCTAssertEqual(try store.importFile(plain).text, "# Hello\n")
        XCTAssertThrowsError(try MarkdownPage(Data("---\ntitle: A\ntitle: B\n---\n".utf8)))
    }

    @MainActor
    func testBranchNavigationMetadataAndOptIn() throws {
        let root = try note("Architecture", "agents runtime Orchid A")
        let child = try note("Runtime", "Orchid B", parent: root)
        let leaf = try note("Leaf", "Orchid C " + (root.pageLink ?? ""), parent: child)
        let other = try note("Runtime", "Orchid D agents runtime")
        let a = try XCTUnwrap(root.page?.id)
        let b = try XCTUnwrap(child.page?.id)
        let c = try XCTUnwrap(leaf.page?.id)
        var properties = try XCTUnwrap(leaf.page)
        properties.tags = ["agents", "runtime"]
        properties.status = "published"
        let tagged = try store.update(leaf, title: leaf.name, text: leaf.text, properties: properties)
        let rows = [root, child, tagged, other]
        var base = KnowledgeCollection(name: "Scope")
        for item in rows { base.set(item, included: true) }
        try store.writeCollections([base])
        let tree = PageTree(rows)
        XCTAssertEqual(tree.ancestors(c).map(\.name), ["Architecture", "Runtime"])
        XCTAssertEqual(tree.backlinks(a).first?.id, leaf.id)
        XCTAssertEqual(tree.links(c).first?.id, root.id)
        XCTAssertEqual(tree.sources(b, descendants: false), [child.digest])
        let scope = tree.sources(b, descendants: true)
        XCTAssertEqual(scope, [child.digest, leaf.digest])
        let location = LibraryLocation()
        location.open(.bases, base: base.id)
        location.filters.tags = ["agents", "runtime"]
        location.filters.under = a
        location.filters.status = "published"
        XCTAssertEqual(LibraryCatalog(saved: rows, groups: [base]).results(location).rows.map(\.id), [leaf.id])
        var move = try XCTUnwrap(child.page)
        move.parent = c
        XCTAssertThrowsError(try store.update(child, title: "Cycle", text: child.text, properties: move))
        move.parent = other.page?.id
        let moved = try store.update(child, title: "Moved", text: child.text, properties: move)
        let next = PageTree([root, moved, tagged, other])
        XCTAssertEqual(next.branch(a), [a])
        XCTAssertEqual(next.ancestors(c).map(\.name), ["Runtime", "Moved"])
        let matches = try KnowledgeIndex(store: store, enabled: [base.id], selection: scope).matches("Orchid", budget: 4096)
        XCTAssertEqual(Set(matches.map(\.id)), scope)
        XCTAssertFalse(KnowledgeIndex.context(matches).contains("published"))
        XCTAssertFalse(KnowledgeIndex.context(matches).contains("Orchid D"))
    }

    func testBackupWithoutPrivateDataAndRecoveryFromMissingAsset() throws {
        let parent = try note("Repeated", "Tiger")
        let child = try note("Repeated", "Lime \(parent.pageLink ?? "")", parent: parent)
        let image = RexyDesktop.LibraryItem(origin: "private-chat", sequence: 99, part: 0, kind: .image,
                                project: "/private/path", conversation: "Confidential", name: "Example", text: "")
        let data = "data:image/png;base64,QUJD"
        let saved = try store.save(image, image: data)
        var base = KnowledgeCollection(name: "Portable")
        for item in [parent, child, saved] { base.set(item, included: true) }
        try store.writeCollections([base])
        let backup = root.appendingPathComponent("copy")
        try store.backup(base, to: backup)
        XCTAssertThrowsError(try store.backup(base, to: backup))
        let markdown = try String(contentsOf: backup.appendingPathComponent(XCTUnwrap(saved.page?.filename)), encoding: .utf8)
        XCTAssertFalse(markdown.contains("private-chat"))
        XCTAssertFalse(markdown.contains("/private/path"))
        XCTAssertTrue(markdown.contains("](assets/"))
        let path = backup.appendingPathComponent("assets").appendingPathComponent(try XCTUnwrap(saved.page?.asset))
        try FileManager.default.removeItem(at: path)
        let fresh = LibraryStore(sessions: root, connection: "clean")
        XCTAssertThrowsError(try fresh.restore(from: backup))
        XCTAssertTrue(try fresh.entries().items.isEmpty)
        XCTAssertTrue(try fresh.collections().isEmpty)
        try Data("ABC".utf8).write(to: path)
        let restored = try fresh.restore(from: backup)
        XCTAssertNotEqual(restored.id, base.id)
        let items = try fresh.entries().items
        XCTAssertEqual(items.count, 3)
        XCTAssertEqual(Set(items.compactMap(\.page?.revision)), Set([parent, child, saved].compactMap(\.page?.revision)))
        XCTAssertEqual(try fresh.image(XCTUnwrap(items.first { $0.kind == .image })), data)
        XCTAssertTrue(try KnowledgeIndex(store: fresh, enabled: []).matches("Lime", budget: 4096).isEmpty)
        XCTAssertEqual(try KnowledgeIndex(store: fresh, enabled: [restored.id]).matches("Lime", budget: 4096).count, 1)
        let another = try fresh.restore(from: backup)
        XCTAssertEqual(another.members, restored.members)
        XCTAssertEqual(try fresh.entries().items.count, 3)
    }

    func testDuplicateIdentityAndSymbolicLinkLeaveOriginalUntouched() throws {
        let first = try note("Original", "A paragraph")
        let path = store.pages.appendingPathComponent(try XCTUnwrap(first.page?.filename))
        let original = try Data(contentsOf: path)
        let file = try FileSnapshot("another.md", kind: "Text",
                                    parts: [DocumentPart("Text", String(decoding: original, as: UTF8.self))])
        XCTAssertThrowsError(try store.importFile(file))
        XCTAssertEqual(try Data(contentsOf: path), original)
        let target = root.appendingPathComponent("outside.md")
        try FileManager.default.moveItem(at: path, to: target)
        try FileManager.default.createSymbolicLink(at: path, withDestinationURL: target)
        XCTAssertNil(store.entry(first.digest))
        XCTAssertThrowsError(try store.update(first, title: "Replacement", text: "Wrong"))
        XCTAssertEqual(try Data(contentsOf: target), original)
    }

    func testUnresolvedParentAndCycleNeverBroadenScope() throws {
        var left = RexyDesktop.LibraryItem.note("Left", text: "one")
        var right = RexyDesktop.LibraryItem.note("Right", text: "two")
        let a = UUID()
        let b = UUID()
        left.page = PageProperties(id: a, parent: b)
        right.page = PageProperties(id: b, parent: a)
        let tree = PageTree([left, right])
        XCTAssertTrue(tree.issues.contains("Parent cycle"))
        XCTAssertThrowsError(try tree.validateMove(UUID(), to: a))
        XCTAssertEqual(tree.ancestors(a).map(\.name), ["Right"])
        let partial = PageTree([left])
        XCTAssertTrue(partial.issues.contains("Parent outside this base"))
        XCTAssertTrue(partial.sources(b, descendants: true).isEmpty)
        XCTAssertTrue(partial.ancestors(a).isEmpty)
    }
}
