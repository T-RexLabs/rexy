import SwiftUI
import XCTest
@testable import RexyDesktop

final class PageAuthoringTests: XCTestCase {
    private let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    private var store: LibraryStore { LibraryStore(sessions: root, connection: "writing") }

    override func tearDownWithError() throws {
        if FileManager.default.fileExists(atPath: root.path) { try FileManager.default.removeItem(at: root) }
    }

    private func note(_ name: String, parent: UUID? = nil, text: String = "") throws -> RexyDesktop.LibraryItem {
        var item = RexyDesktop.LibraryItem.note(name, text: text)
        item.page = PageProperties(parent: parent, tags: [name])
        return try store.save(item, image: nil)
    }

    func testDropTargetsIgnoreClippedRowsAndTheSource() {
        let targets = OutlineTargets()
        let source = UUID()
        let parent = UUID()
        targets.header = CGRect(x: 0, y: 0, width: 200, height: 32)
        targets.viewport = CGRect(x: 0, y: 80, width: 200, height: 90)
        targets.rows[source] = CGRect(x: 0, y: 96, width: 200, height: 30)
        targets.rows[parent] = CGRect(x: 0, y: 64, width: 200, height: 30)
        func drop(_ y: CGFloat) -> OutlineMove? { targets.target(at: CGPoint(x: 60, y: y), moving: source) }
        XCTAssertEqual(drop(16), .parent(nil))
        XCTAssertNil(drop(75))
        XCTAssertEqual(drop(85), .parent(parent))
        XCTAssertNil(drop(105))
        XCTAssertNil(drop(180))
    }

    func testMovePreservesDescendantsRejectsCyclesAndStaleOrForeignDrops() throws {
        let a = try note("A")
        let b = try note("B", parent: a.page?.id)
        let c = try note("C", text: XCTUnwrap(b.pageLink))
        var group = KnowledgeCollection(name: "Manual")
        for item in [a, b, c] { group.set(item, included: true) }
        try store.writeCollections([group])
        let scope = LibraryScope(group, items: [a, b, c])
        let first = try XCTUnwrap(a.page)
        let drag = OutlineDrag(base: group.id, page: first.id, revision: first.revision)
        XCTAssertThrowsError(try store.arrange(drag, move: .parent(b.page?.id), in: scope))
        XCTAssertThrowsError(try store.arrange(drag, move: .parent(UUID()), in: scope))
        let foreign = OutlineDrag(base: UUID(), page: first.id, revision: first.revision)
        XCTAssertThrowsError(try store.arrange(foreign, move: .parent(c.page?.id), in: scope))
        _ = try store.arrange(drag, move: .parent(c.page?.id), in: scope)
        XCTAssertEqual(store.entry(a.digest)?.page?.parent, c.page?.id)
        XCTAssertEqual(store.entry(b.digest)?.page?.parent, a.page?.id)
        XCTAssertEqual(store.entry(c.digest)?.text, b.pageLink)
        XCTAssertThrowsError(try store.arrange(drag, move: .parent(nil), in: scope))
    }

    func testOrderRemainsLocalSurvivesBackupAndDoesNotMutateSharedMarkdown() throws {
        let a = try note("A")
        let b = try note("B")
        var group = KnowledgeCollection(name: "Base")
        var other = KnowledgeCollection(name: "Other")
        for item in [a, b] {
            group.set(item, included: true)
            other.set(item, included: true)
        }
        try store.writeCollections([group, other])
        let scope = LibraryScope(group, items: [a, b])
        let first = try XCTUnwrap(a.page)
        let drag = OutlineDrag(base: group.id, page: first.id, revision: first.revision)
        XCTAssertThrowsError(try store.arrange(drag, move: .parent(b.page?.id), in: scope))
        _ = try store.arrange(drag, move: .sibling(1), in: scope)
        let updated = try XCTUnwrap(store.collections().first)
        XCTAssertEqual(LibraryScope(updated, items: [a,b]).outline.rows.map(\.label), ["B", "A"])
        XCTAssertNil(try store.collections().last?.pageOrder)
        XCTAssertEqual(store.entry(a.digest)?.page, first)
        let dir = root.appendingPathComponent("export")
        try store.backup(updated, to: dir)
        let loaded = try LibraryStore(sessions: root, connection: "fresh").restore(from: dir)
        XCTAssertEqual(loaded.pageOrder, updated.pageOrder)
        let index = dir.appendingPathComponent("index.md")
        let contents = try String(contentsOf: index, encoding: .utf8)
        let invalid = contents.replacingOccurrences(of: first.id.uuidString.lowercased(), with: UUID().uuidString)
        try invalid.write(to: index, atomically: true, encoding: .utf8)
        XCTAssertThrowsError(try store.restore(from: dir))
        XCTAssertEqual(try store.collections().count, 2)
    }

    func testOnlyMarkdownTasksOutsideFencesCanChangeAndOffsetsSurviveUnicode() throws {
        let source = "Å漢\r\n- [ ] Verify\r\n```swift\n- [ ] Ignore\n```\n* [X] Verify\n"
        let tasks = PagePart.parse(source).compactMap { $0.toggle(in: source) }
        XCTAssertEqual(tasks.count, 2)
        let last = try XCTUnwrap(tasks.last)
        XCTAssertEqual((source as NSString).replacingCharacters(in: last.range, with: last.text),
                       source.replacingOccurrences(of: "* [X]", with: "* [ ]"))
        XCTAssertNil(PagePart.parse(source).last?.toggle(in: "Another revision"))
    }

    func testInsertAndEmbedUsePortableMarkdown() throws {
        for value in ["a/b", "```\n", "~~~python\n", "a path"] {
            XCTAssertFalse(PageInsert.canStart(in: value, range: NSRange(location: value.utf16.count, length: 0)))
        }
        let line = "Notes\n"
        let point = NSRange(location: line.utf16.count, length: 0)
        XCTAssertTrue(PageInsert.canStart(in: line, range: point))
        let block = try XCTUnwrap(PageInsert.diagram.replacement(in: line, range: point, selected: ""))
        let result = (line as NSString).replacingCharacters(in: point, with: block.text)
        XCTAssertTrue((result as NSString).substring(with: block.selection).hasPrefix("flowchart"))
        let id = UUID()
        let asset = id.uuidString.lowercased() + ".png"
        XCTAssertEqual(PagePart.parse("![Image](assets/\(asset))").first?.kind, .preview(id, asset: asset))
        XCTAssertEqual(PagePart.parse("[Note](\(id).md#preview)").first?.kind, .preview(id, asset: nil))
        XCTAssertEqual(PagePart.parse("![Image](assets/../\(asset))").first?.kind, .markdown("![Image](assets/../\(asset))"))
    }

    func testSampleLinksInFencesDoNotBecomeBacklinksOrWarnings() throws {
        let target = try note("Example")
        let markup = "````markdown\n```\n\(try XCTUnwrap(target.pageLink))\n[Missing](\(UUID()).md)\n````"
        let source = try note("Reference", text: markup)
        let tree = PageTree([source, target])
        XCTAssertTrue(tree.broken.isEmpty)
        XCTAssertTrue(tree.backlinks(try XCTUnwrap(target.page?.id)).isEmpty)
        XCTAssertFalse(PageInsert.canStart(in: markup + "\n~~~\n", range: NSRange(location: markup.utf16.count + 5, length: 0)))
    }

    @MainActor
    func testScopedConnectionsAndBacklinkContext() throws {
        let a = try note("Alpha")
        let first = try XCTUnwrap(a.page)
        let b = try note("Beta", text: "See \(try XCTUnwrap(a.pageLink)) for details.")
        let c = try note("Charlie", parent: b.page?.id)
        let d = try note("Delta")
        let hidden = try note("Private", parent: first.id)
        var group = KnowledgeCollection(name: "Manual")
        for item in [a,b,c,d] { group.set(item, included: true) }
        let tree = LibraryScope(group, items: [a,b,c,d,hidden]).tree
        XCTAssertEqual(PageNetwork.nearby(tree, focus: first.id, depth: 2, relation: .all).map(\.name), ["Beta","Charlie"])
        XCTAssertEqual(PageNetwork.nearby(tree, focus: first.id, depth: 3, relation: .links).map(\.name), ["Beta"])
        XCTAssertTrue(PageNetwork.nearby(tree, focus: first.id, depth: 1, relation: .hierarchy).isEmpty)
        let graph = PageNetwork(tree, relation: .all)
        XCTAssertEqual(graph.nodes.count, 4)
        XCTAssertEqual(graph.visible(query: "del", tag: "Delta").first?.edges, [])
        XCTAssertEqual(BacklinkList.excerpt(b.text, filename: first.filename), "See Alpha for details.")
    }
}
