import XCTest
@testable import RexyDesktop

final class LibraryFilingTests: XCTestCase {
    let source = LibraryOrigin(chat: SidebarChat(url: URL(fileURLWithPath: "/sample"), id: "original", connection: "offline"),
                               project: "Sample", title: "Test conversation")
    let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    var store: LibraryStore { LibraryStore(sessions: folder, connection: "test") }

    override func tearDown() {
        try? FileManager.default.removeItem(at: folder)
        super.tearDown()
    }

    func testSaveUnderParentAndReuseEditedCopyAcrossBases() throws {
        let parent = try store.save(.note("Parent"), image: nil)
        var one = KnowledgeCollection(name: "Field")
        one.set(parent, included: true)
        let two = KnowledgeCollection(name: "Reports")
        try store.writeCollections([one, two])
        let item = source.item(1, .section, "Morning", "Original")
        let selection = LibraryFiling(groups: [one, two], base: one.id, target: parent)
        let filed = try selection.file(item, in: store)
        XCTAssertEqual(filed.page?.parent, parent.page?.id)
        XCTAssertTrue(try store.collections()[0].contains(filed))
        XCTAssertThrowsError(try selection.file(source.item(2, .section, "Another", "Later"), in: store))
        let receipt = LibraryReceipt(reply: item.reference, item: filed, base: one.id, appended: false)
        let edited = try store.update(filed, title: "Revised", text: "Revised content")
        XCTAssertEqual(receipt.resolve(in: store)?.name, "Revised")
        let share = LibraryFiling(groups: try store.collections(), base: two.id, existing: edited)
        let result = try share.file(item, in: store)
        XCTAssertEqual(result.text, "Revised content")
        XCTAssertEqual(result.page, edited.page)
        XCTAssertTrue(try store.collections().allSatisfy { $0.contains(edited) })
        XCTAssertEqual(try store.entries().items.count, 2)
        try store.writeCollections([try store.collections()[1]])
        XCTAssertNil(receipt.resolve(in: store))
    }

    func testLibraryOnlyAndDiagramAppend() throws {
        let reply = source.item(1, .reply, "Log", "Morning")
        let filed = try LibraryFiling(groups: [], base: nil).file(reply, in: store)
        XCTAssertTrue(try store.collections().isEmpty)
        let fence = String(repeating: "\u{60}", count: 3)
        let diagram = source.item(2, .diagram, "Flow", fence + "mermaid\ngraph TD\nA-->B\n" + fence)
        var group = KnowledgeCollection(name: "Field")
        group.set(filed, included: true)
        try store.writeCollections([group])
        let target = LibraryFiling(groups: [group], base: group.id, target: filed, append: true)
        XCTAssertEqual(try target.file(diagram, in: store).text, "Morning\n\n" + diagram.text)
    }

    func testAppendPreservesMarkdownRejectsStaleAndDuplicate() throws {
        var note = LibraryItem.note("Log", text: "[Page](other.md)")
        note.page = PageProperties(tags: ["field"])
        let target = try store.save(note, image: nil)
        var group = KnowledgeCollection(name: "Field")
        group.set(target, included: true)
        try store.writeCollections([group])
        var selection = LibraryFiling(groups: [group], base: group.id, target: target, append: true)
        let code = source.item(4, .code, "Example", "print(\"\u{60}\u{60}\u{60}\")")
        let updated = try selection.file(code, in: store)
        let fence = String(repeating: "\u{60}", count: 4)
        XCTAssertEqual(updated.text, note.text + "\n\n" + fence + "\n" + code.text + "\n" + fence)
        XCTAssertEqual(updated.page?.tags, ["field"])
        XCTAssertThrowsError(try selection.file(source.item(5, .reply, "New", "Never overwrite"), in: store))
        selection.target = updated
        XCTAssertThrowsError(try selection.file(code, in: store))
        XCTAssertEqual(store.entry(target.digest)?.text, updated.text)
        XCTAssertEqual(try store.entries().items.count, 1)
    }

    func testSentRowRoundTripWithRepeatedTextAndChangedMembership() throws {
        let excerpt = "Höjd 78"
        let original = source.item(1, .reply, "Station", "Ö\n\n" + excerpt + "\n\n" + excerpt)
        let saved = try store.save(original, image: nil)
        var group = KnowledgeCollection(name: "Field")
        group.set(saved, included: true)
        try store.writeCollections([group])
        let index = try KnowledgeIndex(store: store, enabled: [group.id])
        let match = try XCTUnwrap(index.passages.last)
        let link = try XCTUnwrap(LibraryCitation(match, row: 0, groups: index.groups))
        let restored = try JSONDecoder().decode(LibraryCitation.self, from: JSONEncoder().encode(link))
        let record = try XCTUnwrap(KnowledgeIndex.unpack("Read" + KnowledgeIndex.context([match])))
        XCTAssertTrue(restored.matches(record.sources[0]))
        XCTAssertFalse(restored.matches(.init(collection: group.name, name: "Station", text: "Different")))
        let page = try restored.resolve(in: store)
        XCTAssertEqual(restored.highlight(in: page, excerpt: excerpt), (page.text as NSString).range(of: excerpt, options: .backwards))
        let renamed = try store.update(saved, title: "New", text: saved.text)
        XCTAssertNil(restored.highlight(in: renamed, excerpt: excerpt))
        let moved = try store.update(renamed, title: "New", text: "Later\n\n" + excerpt)
        XCTAssertEqual(restored.highlight(in: moved, excerpt: excerpt)?.location, 7)
        try store.writeCollections([KnowledgeCollection(id: group.id, name: group.name)])
        XCTAssertThrowsError(try restored.resolve(in: store))
        try store.delete(moved)
        let replacement = try store.save(original, image: nil)
        group.set(replacement, included: true)
        try store.writeCollections([group])
        XCTAssertThrowsError(try restored.resolve(in: store))
    }
}
