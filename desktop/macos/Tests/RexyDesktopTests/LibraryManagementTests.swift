import XCTest
import RexyClient
@testable import RexyDesktop

final class LibraryManagementTests: XCTestCase {
    private let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    private var store: LibraryStore { LibraryStore(sessions: root, connection: "test") }

    override func tearDownWithError() throws {
        if FileManager.default.fileExists(atPath: root.path) { try FileManager.default.removeItem(at: root) }
    }

    private func origin(_ region: String) -> LibraryOrigin {
        let chat = SidebarChat(url: root.appendingPathComponent(region + "/Trek"), id: region, connection: "test")
        return LibraryOrigin(chat: chat, project: "Trek", title: "Test")
    }

    func testProjectsAndDatesCombineWithPropertiesInsideAndOutsideBase() throws {
        let north = origin("North")
        let now = Date()
        var a = north.item(1, .document, "Guide", "North")
        a.saved = now.addingTimeInterval(-120 * 86400)
        a.modified = now
        a.page = PageProperties(tags: ["A"], status: "Ready")
        var b = origin("South").item(2, .document, "Guide", "South")
        b.saved = a.saved
        b.modified = now
        b.page = PageProperties(tags: ["A"], status: "Ready")
        let items = [a, b]
        XCTAssertEqual(LibraryProject.choices(items).map(\.label), ["Trek · North", "Trek · South"])
        var legacy = a
        legacy.projectID = nil
        XCTAssertEqual(legacy.projectKey, LibraryProject.unknown)
        XCTAssertEqual(legacy.resolvingProject(in: [a.origin: north]).projectKey, a.projectKey)
        var group = KnowledgeCollection(name: "Guides")
        for item in items { group.set(item, included: true) }
        let scope = LibraryScope(group, items: items)
        var filters = LibraryFilters(project: a.projectKey, kind: .document, tags: ["a"], status: "Ready",
                                     ownership: .saved, source: .chat, availability: .available,
                                     created: .older, modified: .today)
        for base in [nil, scope] {
            let results = try filters.results(items, scope: base, adding: false, chats: [a.origin, b.origin], now: now)
            XCTAssertEqual(results.map(\.id), [a.id])
        }
        filters.availability = .missing
        XCTAssertTrue(try filters.results(items, scope: scope, adding: false, chats: [a.origin]).isEmpty)
    }

    @MainActor
    func testStorageBackAndReset() {
        let location = LibraryLocation()
        let id = UUID()
        location.open(.bases, base: id)
        location.filters.source = .imported
        location.selection = ["visible"]
        location.visit(.storage)
        XCTAssertTrue(location.selection.isEmpty)
        location.back()
        XCTAssertEqual(location.filters.source, .imported)
        XCTAssertEqual(location.selection, ["visible"])
        location.clearFilters()
        XCTAssertEqual(location.filters, LibraryFilters())
        XCTAssertEqual(location.base, id)
        XCTAssertTrue(location.selection.isEmpty)
    }

    func testLinkedDatesDoNotInventDatesForOldEvents() throws {
        let data = Data(#"{"sequence":1,"kind":"user","atMs":12000,"text":"Photo","imageCount":1}"#.utf8)
        let event = try JSONDecoder().decode(Event.self, from: data)
        let link = try XCTUnwrap(origin("North").linked(event, previous: []).first)
        XCTAssertEqual(link.ownership, .linked)
        XCTAssertEqual(link.createdAt, Date(timeIntervalSince1970: 12))
        let undated = origin("North").item(2, .image, "Earlier", "")
        let rows = try LibraryFilters(created: .unknown).results([link, undated], scope: nil, adding: false)
        XCTAssertEqual(rows.map(\.id), [undated.id])
        let copy = try store.save(link, image: "data:image/png;base64,AA==")
        XCTAssertEqual(copy.createdAt, copy.saved)
        XCTAssertEqual(copy.ownership, .saved)
        let saved = try store.entries().items
        XCTAssertEqual(LibraryCatalog.merged(saved: saved, linked: [link]).map(\.ownership), [.saved])
        try store.delete(copy)
        let remaining = try store.entries().items
        XCTAssertEqual(LibraryCatalog.merged(saved: remaining, linked: [link]).map(\.ownership), [.linked])
    }

    func testDeletingIndependentImportLeavesOriginalFileUntouched() throws {
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let source = root.appendingPathComponent("source.txt")
        try Data("Original".utf8).write(to: source)
        let result = try store.importFiles([source], into: nil, groups: [])
        let item = try XCTUnwrap(result.saved.first)
        XCTAssertEqual(item.sourceKind, .imported)
        XCTAssertEqual(item.availability([]), .local)
        let updated = try store.update(item, title: "Revised", text: "Changed")
        try store.delete(updated)
        XCTAssertTrue(try store.entries().items.isEmpty)
        XCTAssertEqual(try Data(contentsOf: source), Data("Original".utf8))
    }

    func testBytesIncludeImageAndPrivateRecordsOnceAcrossBases() throws {
        let item = try store.save(.note("Guide", text: "One"), image: nil)
        let picture = origin("North").item(1, .image, "Map", "")
        let data = Data(repeating: 1, count: 4096)
        let photo = try store.save(picture, image: "data:image/png;base64," + data.base64EncodedString())
        var a = KnowledgeCollection(name: "Travel")
        var b = KnowledgeCollection(name: "Trips")
        a.set(item, included: true)
        b.set(item, included: true)
        let groups = [a, b]
        try store.writeCollections(groups)
        let usage = try store.usage(saved: [item, picture, photo], groups: groups, chats: [])
        let files = try XCTUnwrap(FileManager.default.enumerator(at: store.folder, includingPropertiesForKeys: nil))
        var bytes: Int64 = 0
        for case let file as URL in files {
            if try file.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true {
                bytes += Int64(try Data(contentsOf: file).count)
            }
        }
        XCTAssertFalse(usage.incomplete)
        XCTAssertEqual(usage.total, bytes)
        XCTAssertEqual(usage.types.map(\.bytes).reduce(0, +), bytes)
        XCTAssertEqual(usage.entries.map(\.id), [photo.id, item.id])
        XCTAssertGreaterThan(usage.entries[0].bytes, Int64(data.count))
        XCTAssertTrue(usage.entries[0].missingChat)
        XCTAssertEqual(usage.bases.map(\.bytes), Array(repeating: usage.entries[1].bytes, count: 2))
        XCTAssertEqual(usage.entries[1].item.ownership, .authored)
        let asset = try store.assets.appendingPathComponent(XCTUnwrap(photo.page?.asset))
        try FileManager.default.removeItem(at: asset)
        let outside = root.appendingPathComponent("outside")
        try data.write(to: outside)
        try FileManager.default.createSymbolicLink(at: asset, withDestinationURL: outside)
        let broken = try store.usage(saved: [item, photo], groups: groups, chats: [])
        XCTAssertTrue(broken.incomplete)
        XCTAssertEqual(broken.total, bytes - Int64(data.count))
        XCTAssertEqual(broken.entries.first { $0.id == photo.id }?.canDelete, false)
        let deletion = LibraryChange(action: .delete, items: [item, photo], source: nil, groups: groups)
        XCTAssertThrowsError(try store.apply(deletion))
        XCTAssertEqual(try store.collections(), groups)
        XCTAssertEqual(store.entry(item.digest)?.text, "One")
        XCTAssertEqual(try Data(contentsOf: outside), data)
    }

    func testReviewExcludesBaseMembersNotesAndRecoverableEdits() throws {
        let source = origin("North")
        let first = try store.save(source.item(1, .reply, "Outside", "One"), image: nil)
        let second = try store.save(source.item(2, .reply, "Inside", "Two"), image: nil)
        let third = try store.save(.note("Personal"), image: nil)
        let fourth = try store.save(source.item(4, .reply, "Interrupted", "Four"), image: nil)
        let saved = [first, second, third, fourth]
        var base = KnowledgeCollection(name: "Trips")
        base.set(second, included: true)
        try store.writeCollections([base])
        var draft = try PageDraft(fourth, page: XCTUnwrap(fourth.page))
        draft.text = "Recovered"
        try store.checkpoint(fourth, draft: draft, interrupted: true)
        let record = try XCTUnwrap(store.recovery(fourth))
        XCTAssertTrue(record.canResume(fourth))
        let usage = try store.usage(saved: saved, groups: [base], chats: [source.chat.reference])
        let future = Date().addingTimeInterval(120 * 86400)
        func review(_ interval: LibraryRetention) -> [String] {
            usage.entries.filter { interval.includes($0, now: future) }.map(\.id)
        }
        XCTAssertEqual(review(.keep), [])
        XCTAssertEqual(review(.quarter), [first.id])
        XCTAssertEqual(review(.year), [])
        XCTAssertFalse(usage.entries.contains(where: \.missingChat))
        let deletion = LibraryChange(action: .delete, items: saved, source: nil, groups: [base])
        XCTAssertThrowsError(try store.apply(deletion))
        XCTAssertEqual(try store.collections(), [base])
        XCTAssertEqual(try store.entries().items.count, 4)
        let current = try store.update(fourth, title: fourth.name, text: "External change")
        XCTAssertFalse(record.canResume(current))
        try store.clearRecovery(current)
        XCTAssertThrowsError(try store.apply(deletion))
        XCTAssertEqual(store.entry(first.digest)?.text, "One")
        XCTAssertEqual(store.entry(fourth.digest)?.text, "External change")
    }
}
