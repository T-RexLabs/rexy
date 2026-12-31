import XCTest
@testable import RexyDesktop

final class LibraryChangesTests: XCTestCase {
    let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    var store: LibraryStore { LibraryStore(sessions: root, connection: "manage") }

    override func tearDownWithError() throws {
        if FileManager.default.fileExists(atPath: root.path) { try FileManager.default.removeItem(at: root) }
    }

    func testCreateDuplicateAndRemoveSharedParent() throws {
        let base = KnowledgeCollection(name: "Field guide")
        var create = LibraryChange(action: .create, items: [], source: nil, groups: [], destination: base.id,
                                   title: "  ", newBase: base)
        XCTAssertThrowsError(try store.apply(create))
        XCTAssertTrue(try store.entries().items.isEmpty)
        XCTAssertTrue(try store.collections().isEmpty)
        create.title = "Atlas"
        let first = try store.apply(create)
        let parent = try store.update(XCTUnwrap(first.saved.first), title: "Atlas", text: "One")
        let child = LibraryChange(action: .child, items: [parent], source: first.groups[0], groups: first.groups,
                                  destination: base.id, title: "East")
        let second = try store.apply(child)
        XCTAssertEqual(second.saved.first?.page?.parent, parent.page?.id)
        let duplicate = LibraryChange(action: .duplicate, items: [parent], source: second.groups[0],
                                      groups: second.groups, title: "Other")
        let copy = try XCTUnwrap(store.apply(duplicate).saved.first)
        XCTAssertNotEqual(copy.page?.id, parent.page?.id)
        XCTAssertEqual(copy.text, "One")
        _ = try store.update(copy, title: "Other", text: "Two")
        XCTAssertEqual(store.entry(parent.digest)?.text, "One")
        let remove = LibraryChange(action: .remove, items: [parent], source: second.groups[0], groups: second.groups)
        XCTAssertEqual(remove.remainingChildren(in: try store.entries().items), 1)
        let result = try store.apply(remove)
        XCTAssertFalse(result.groups[0].contains(parent))
        XCTAssertTrue(result.groups[0].contains(second.saved[0]))
        XCTAssertNotNil(store.entry(parent.digest))
    }

    func testMoveAndDeleteValidateWholeBatchAndPreserveOtherBases() throws {
        let a = try store.save(.note("A", text: "A"), image: nil)
        let b = try store.save(.note("B", text: "B"), image: nil)
        var from = KnowledgeCollection(name: "From")
        let to = KnowledgeCollection(name: "To")
        var third = KnowledgeCollection(name: "Shared")
        from.set(a, included: true)
        from.set(b, included: true)
        third.set(b, included: true)
        let before = [from, to, third]
        try store.writeCollections(before)
        let move = LibraryChange(action: .move, items: [a, b], source: from, groups: before, destination: to.id)
        let moved = try store.apply(move)
        XCTAssertTrue(moved.groups[0].members.isEmpty)
        XCTAssertEqual(moved.groups[1].members, from.members)
        XCTAssertEqual(moved.groups[2], third)
        XCTAssertThrowsError(try store.apply(move))
        let delete = LibraryChange(action: .delete, items: [a, b], source: nil, groups: moved.groups)
        XCTAssertEqual(delete.affectedBases, ["To", "Shared"])
        let updated = try store.update(b, title: "Changed", text: "B")
        XCTAssertThrowsError(try store.apply(delete))
        XCTAssertNotNil(store.entry(a.digest))
        XCTAssertEqual(try store.collections(), moved.groups)
        let retry = LibraryChange(action: .delete, items: [a, updated], source: nil, groups: moved.groups)
        XCTAssertTrue(try store.apply(retry).failures.isEmpty)
        XCTAssertTrue(try store.collections().allSatisfy { $0.members.isEmpty })
        XCTAssertTrue(try store.entries().items.isEmpty)
    }

    @MainActor
    func testChooseVisibleOnlyAndRollBackMissingImage() throws {
        let saved = try store.save(.note("Local"), image: nil)
        let linked = RexyDesktop.LibraryItem(origin: "chat", sequence: 3, part: 0, kind: .document,
                                              project: "P", conversation: "Test", name: "Report", text: "Text")
        let missing = RexyDesktop.LibraryItem(origin: "chat", sequence: 4, part: 0, kind: .image,
                                               project: "P", conversation: "Test", name: "Image", text: "")
        let base = KnowledgeCollection(name: "Test")
        try store.writeCollections([base])
        let catalog = LibraryCatalog(saved: [saved], linked: [linked, missing], groups: [base])
        let location = LibraryLocation()
        location.visit(.bases, base: base.id, adding: true)
        location.selection = [saved.digest, linked.digest, missing.digest]
        location.filters.query = "Report"
        XCTAssertEqual(catalog.results(location).selected(location.selection).map(\.id), [linked.id])
        location.back()
        XCTAssertTrue(location.selection.isEmpty)
        let failed = LibraryChange(action: .add, items: [linked, missing], source: nil, groups: [base], destination: base.id)
        XCTAssertThrowsError(try store.apply(failed))
        XCTAssertNil(store.entry(linked.digest))
        XCTAssertEqual(try store.collections(), [base])
        let add = LibraryChange(action: .add, items: [linked, saved], source: nil, groups: [base], destination: base.id)
        let result = try store.apply(add)
        XCTAssertEqual(result.saved.map(\.id), [linked.id])
        XCTAssertEqual(result.groups[0].members.count, 2)
        XCTAssertTrue(result.groups[0].contains(saved))
    }

    func testRenameImageKeepsTheAssetAndMembership() throws {
        let photo = RexyDesktop.LibraryItem(origin: "chat", sequence: 4, part: 0, kind: .image,
                                            project: "P", conversation: "Test", name: "Image", text: "")
        let image = "data:image/png;base64,QUJD"
        let item = try store.save(photo, image: image)
        var group = KnowledgeCollection(name: "Maps")
        group.set(item, included: true)
        try store.writeCollections([group])
        let rename = LibraryChange(action: .rename, items: [item], source: group, groups: [group], title: "Trail")
        let updated = try XCTUnwrap(store.apply(rename).saved.first)
        XCTAssertEqual(store.entry(item.digest)?.name, "Trail")
        XCTAssertTrue(group.contains(updated))
        XCTAssertEqual(updated.page?.asset, item.page?.asset)
        XCTAssertEqual(try store.image(updated), image)
        XCTAssertThrowsError(try store.update(updated, title: "Trail", text: "Other"))
        XCTAssertThrowsError(try store.apply(rename))
    }

    func testImportReportsBadFileAndKeepsOriginals() throws {
        let base = KnowledgeCollection(name: "Imported")
        try store.writeCollections([base])
        let files = ["a.txt", "b.md", "c.md"].map { root.appendingPathComponent($0) }
        let texts = ["Alpha", "# Beta", "---\ntitle: unclosed"]
        for (url, text) in zip(files, texts) { try Data(text.utf8).write(to: url) }
        let result = try store.importFiles(files, into: base, groups: [base])
        XCTAssertEqual(result.saved.map(\.text), Array(texts.prefix(2)))
        XCTAssertEqual(result.groups[0].members.count, 2)
        XCTAssertEqual(result.failures.count, 1)
        XCTAssertTrue(result.failures[0].contains("c.md"))
        XCTAssertEqual(try files.map { try String(contentsOf: $0, encoding: .utf8) }, texts)
    }
}
