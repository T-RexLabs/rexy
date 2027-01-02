import XCTest
@testable import RexyDesktop

final class LibraryHealthTests: XCTestCase {
    let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    var store: LibraryStore { LibraryStore(sessions: root, connection: "test") }

    override func tearDown() {
        try? FileManager.default.removeItem(at: root)
        super.tearDown()
    }

    private func group(_ items: [RexyDesktop.LibraryItem]) -> KnowledgeCollection {
        var base = KnowledgeCollection(name: UUID().uuidString)
        for item in items { base.set(item, included: true) }
        return base
    }

    func testMergeAndRevisionCheck() throws {
        let saved = try store.save(.note("Original", text: "First\nSecond\n"), image: nil)
        var draft = try PageDraft(saved, page: XCTUnwrap(saved.page))
        draft.text = "Local\nSecond\n"
        draft.title = "My title"
        draft.tags = "alpha, beta"
        var disk = try XCTUnwrap(saved.page)
        disk.status = "Published"
        let current = try store.update(saved, title: "Their title", text: "First\nOutside\n", properties: disk)
        var review = try PageMerge(original: saved, draft: draft, latest: current)
        XCTAssertEqual(review.conflicts, [.title])
        review.choose(.title, from: review.disk)
        XCTAssertEqual(review.result.title, "Their title")
        XCTAssertEqual(review.result.text, "Local\nOutside\n")
        XCTAssertEqual(review.result.properties.tags, ["alpha", "beta"])
        XCTAssertEqual(review.result.properties.status, "Published")
        let next = try store.update(current, title: "Again", text: "Another\nOutside\n")
        XCTAssertThrowsError(try store.update(review.latest, title: review.result.title,
                                              text: review.result.text, properties: review.result.properties))
        XCTAssertEqual(store.entry(saved.digest)?.text, next.text)
        let retry = try PageMerge(original: current, draft: review.result, latest: next)
        XCTAssertEqual(retry.conflicts, [.body])
        XCTAssertNil(PageMerge.combine("a\nb", "a\none\nb", "a\ntwo\nb"))
        XCTAssertEqual(PageMerge.combine("a\r\nb", "a\r\nö", "ä\r\nb"), "ä\r\nö")
        XCTAssertThrowsError(try PageMerge(original: saved, draft: draft, latest: .note("Different")))
    }

    func testPrivateDraftSurvivesReopeningAndIsExcludedFromBackupAndSearch() throws {
        let saved = try store.save(.note("Station", text: "Published"), image: nil)
        let base = group([saved])
        try store.writeCollections([base])
        var draft = try PageDraft(saved, page: XCTUnwrap(saved.page))
        draft.text = "privatecode8243"
        try store.checkpoint(saved, draft: draft)
        let reopened = LibraryStore(sessions: root, connection: "test")
        XCTAssertEqual(try reopened.recovery(saved)?.draft, draft)
        XCTAssertEqual(try reopened.health(base: base.id).issues.map(\.kind), [.draft])
        let index = try KnowledgeIndex(store: reopened, enabled: [base.id])
        XCTAssertTrue(index.matches(draft.text, budget: 4096).isEmpty)
        let backup = root.appendingPathComponent("backup")
        try reopened.backup(base, to: backup)
        let other = LibraryStore(sessions: root, connection: "other")
        _ = try other.restore(from: backup)
        let restored = try XCTUnwrap(other.entries().items.first)
        XCTAssertEqual(restored.text, "Published")
        XCTAssertNil(try other.recovery(restored))
        try reopened.clearRecovery(saved)
        XCTAssertNil(try reopened.recovery(saved))
        try reopened.checkpoint(saved, draft: draft)
        XCTAssertThrowsError(try reopened.delete(saved))
        XCTAssertEqual(try reopened.recovery(saved)?.draft, draft)
        try reopened.clearRecovery(saved)
        try reopened.delete(saved)
        XCTAssertFalse(FileManager.default.fileExists(atPath: reopened.draftURL(saved).path))
    }

    func testReportAndRestoreAreScopedAndRejectWrongOrOccupiedFiles() throws {
        let target = try store.save(.note("Lookout"), image: nil)
        let link = try store.save(.note("Trail", text: XCTUnwrap(target.pageLink)), image: nil)
        let wind = try store.save(.note("Wind", text: "Text"), image: nil)
        let base = group([target, link, wind])
        let other = group([try store.save(.note("Separate"), image: nil)])
        try store.writeCollections([base, other])
        let file = try store.pages.appendingPathComponent(XCTUnwrap(target.page?.filename))
        let backup = root.appendingPathComponent("before.md")
        let malformed = try store.pages.appendingPathComponent(XCTUnwrap(wind.page?.filename))
        let original = try Data(contentsOf: malformed)
        try FileManager.default.moveItem(at: file, to: backup)
        try Data("---\ntitle: Wind\ntags: wrong\nid: \(XCTUnwrap(wind.page?.id))\n---\n".utf8).write(to: malformed)
        let issues = try store.health(base: base.id).issues
        XCTAssertEqual(issues.count, 3)
        XCTAssertEqual(issues.first { $0.kind == .invalid }?.name, "Wind")
        XCTAssertEqual(issues.first { $0.kind == .link }?.link, target.page?.filename)
        XCTAssertTrue(try store.health(base: other.id).issues.isEmpty)
        let missing = try XCTUnwrap(issues.first { $0.kind == .page })
        try original.write(to: malformed)
        XCTAssertThrowsError(try store.restoreMissing(missing, base: base.id, from: malformed))
        XCTAssertThrowsError(try store.restoreMissing(missing, base: other.id, from: backup))
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
        try store.restoreMissing(missing, base: base.id, from: backup)
        XCTAssertThrowsError(try store.restoreMissing(missing, base: base.id, from: backup))
        XCTAssertTrue(try store.health(base: base.id).issues.isEmpty)
        XCTAssertEqual(try store.collections(), [base, other])
    }

    func testMissingOriginalAndUnreadableCheckpointAreSeparateProblems() throws {
        let saved = try store.save(.note("Missing original", text: "First"), image: nil)
        let page = try XCTUnwrap(saved.page)
        var draft = PageDraft(saved, page: page)
        draft.text = "Private edit"
        try store.checkpoint(saved, draft: draft)
        let url = store.pages.appendingPathComponent(page.filename)
        let bytes = try Data(contentsOf: url)
        try FileManager.default.removeItem(at: url)
        let issues = try store.health(base: nil).issues
        XCTAssertEqual(issues.map(\.kind), [.draft, .page])
        let item = try XCTUnwrap(issues.first?.item)
        XCTAssertEqual(try store.recovery(item)?.draft.text, "Private edit")
        try Data("invalid".utf8).write(to: store.draftURL(saved))
        XCTAssertEqual(try store.health(base: nil).issues.map(\.kind), [.page, .damagedDraft])
        XCTAssertThrowsError(try store.recovery(item))
        try bytes.write(to: url)
        let issue = try XCTUnwrap(store.health(base: nil).issues.first)
        XCTAssertEqual(issue.kind, .damagedDraft)
        XCTAssertEqual(issue.name, saved.name)
    }

    func testAttachmentCheckAndRestore() throws {
        let image = RexyDesktop.LibraryItem(origin: "image", sequence: 1, part: 0, kind: .image,
                                           project: "", conversation: "", name: "Photo", text: "")
        let data = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
        let saved = try store.save(image, image: "data:image/png;base64," + data)
        let filename = try XCTUnwrap(saved.page?.asset)
        let backup = root.appendingPathComponent(filename)
        let path = store.assets.appendingPathComponent(filename)
        try FileManager.default.moveItem(at: path, to: backup)
        let issue = try XCTUnwrap(store.health(base: nil).issues.first)
        XCTAssertEqual(issue.kind, .image)
        let bad = store.legacy.appendingPathComponent(filename)
        try Data("invalid".utf8).write(to: bad)
        XCTAssertThrowsError(try store.restoreMissing(issue, base: nil, from: bad))
        try store.restoreMissing(issue, base: nil, from: backup)
        XCTAssertTrue(try store.health(base: nil).issues.isEmpty)
        try Data("invalid".utf8).write(to: path)
        XCTAssertEqual(try store.health(base: nil).issues.first?.kind, .attachment)
    }

    func testParentDiagnosticsAndRepairingLinkTargets() throws {
        var a = RexyDesktop.LibraryItem.note("A")
        var b = RexyDesktop.LibraryItem.note("B")
        a.page = PageProperties()
        b.page = PageProperties(parent: a.page?.id)
        a.page?.parent = b.page?.id
        let first = try store.save(a, image: nil)
        let second = try store.save(b, image: nil)
        let both = group([first, second])
        let only = group([first])
        try store.writeCollections([both, only])
        XCTAssertEqual(try store.health(base: both.id).issues.map(\.kind), [.cycle, .cycle])
        XCTAssertEqual(try store.health(base: only.id).issues.map(\.kind), [.parent])
        let choice = try PageLinkChoice(id: XCTUnwrap(b.page?.id), name: "B", detail: "", filename: XCTUnwrap(b.page?.filename))
        let previous = UUID().uuidString + ".md"
        let link = "[Old](./" + previous + "#section)"
        let range = (link as NSString).range(of: previous)
        let text = choice.replacement(in: link, range: range, label: previous)
        XCTAssertEqual((link as NSString).replacingCharacters(in: range, with: text), "[Old](./\(choice.filename)#section)")
    }
}
