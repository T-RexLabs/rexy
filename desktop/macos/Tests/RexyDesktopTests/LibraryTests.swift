import AppKit
import RexyClient
import XCTest
@testable import RexyDesktop

final class LibraryTests: XCTestCase {
    let source = LibraryOrigin(chat: SidebarChat(url: URL(fileURLWithPath: "/sample"), id: "session", connection: "offline"),
                               project: "Sample", title: "Test conversation")

    func testLibraryImportsTheTextOnceAndKeepsTheOriginalSeparate() throws {
        let pages = [DocumentPart("One", "Rose"), DocumentPart("Two", "Dahlia")]
        let short = try FileSnapshot("field.pdf", kind: "PDF text", parts: pages)
        XCTAssertEqual(try LibraryItem.imported(short).text, "[One]\nRose\n\n[Two]\nDahlia")
        let long = String(repeating: "åb", count: 4200)
        let file = try FileSnapshot("test.md", kind: "Text", parts: [DocumentPart("Text", long)])
        let copy = try LibraryItem.imported(file)
        XCTAssertEqual(copy.text, long)
        XCTAssertFalse(copy.isNote)
        XCTAssertNotEqual(copy.id, try LibraryItem.imported(file).id)
        let archive = try FileSnapshot("sample.zip", kind: "ZIP", parts: pages, archive: true)
        XCTAssertThrowsError(try LibraryItem.imported(archive))
    }

    func testLibraryUsesOnlyAdmittedImagesAndCompletedFences() throws {
        func items(_ kind: String, _ text: String, count: Int? = nil) throws -> [RexyDesktop.LibraryItem] {
            var object: [String: Any] = ["sequence": 21, "kind": kind, "text": text]
            object["imageCount"] = count
            let event = try JSONDecoder().decode(Event.self, from: JSONSerialization.data(withJSONObject: object))
            return source.linked(event, previous: [])
        }
        let text = "[Image #1]\n\nAttached file: example.txt\nOrchid\n[End of attachment]"
        XCTAssertEqual(try items("user", text).map(\.kind), [.document])
        let files = try items("user", text, count: 2)
        XCTAssertEqual(files.map(\.kind), [.document, .image, .image])
        XCTAssertEqual(Set(files.map(\.id)).count, 3)
        XCTAssertTrue(files[0].matches("orchid"))
        XCTAssertTrue(files[1].matches(files[1].locator))
        XCTAssertTrue(try items("assistant", text).isEmpty)
        let markdown = "## Flow\n```Mermaid\nflowchart LR\nA-->B\n```"
        XCTAssertTrue(try items("user", markdown).isEmpty)
        XCTAssertTrue(try items("assistant", String(markdown.dropLast())).isEmpty)
        let diagram = try XCTUnwrap(items("assistant", markdown).first)
        XCTAssertEqual(diagram.name, "Flow")
        XCTAssertEqual(diagram.diagram, "flowchart LR\nA-->B\n")
        XCTAssertEqual(try diagram.snapshot(image: nil).preview, diagram.text)
    }

    func testPreservesSectionsAndCodeWithoutCombiningAdjacentHeadings() throws {
        let reply = "# One\n```python\n# comment\nprint(7)\n```\n\n## Two\nAnother paragraph\n## Two\nLast"
        let passages = LibraryPassages(reply)
        XCTAssertEqual(passages.sections.map(\.name), ["One", "Two", "Two"])
        XCTAssertEqual(passages.sections[0].text, "# One\n```python\n# comment\nprint(7)\n```")
        XCTAssertEqual(passages.sections.last?.text, "## Two\nLast")
        let long = String(repeating: "åb", count: 3200)
        let snapshot = try source.item(2, .code, "Code", long).snapshot(image: nil)
        XCTAssertGreaterThan(snapshot.options.count, 1)
        XCTAssertEqual(snapshot.options.map(\.text).joined(), long)
    }

    func testExplicitSaveIsPrivateIndependentAndReversible() throws {
        let temp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: temp) }
        let store = LibraryStore(sessions: temp, connection: "first")
        let item = source.item(22, .image, "../image", "", part: 1)
        XCTAssertThrowsError(try store.save(item, image: nil))
        XCTAssertTrue(try store.entries().items.isEmpty)
        let image = "data:image/png;base64,QUJD"
        let saved = try store.save(item, image: image)
        XCTAssertThrowsError(try store.save(item, image: image))
        let reopened = LibraryStore(sessions: temp, connection: "first")
        let entry = try XCTUnwrap(reopened.entries().items.first)
        XCTAssertEqual(entry.id, item.id)
        XCTAssertEqual(try reopened.image(entry), image)
        XCTAssertTrue(try LibraryStore(sessions: temp, connection: "second").entries().items.isEmpty)
        XCTAssertThrowsError(try reopened.delete(item))
        try reopened.delete(saved)
        XCTAssertTrue(try store.entries().items.isEmpty)
        XCTAssertThrowsError(try store.image(entry))
    }

    func testOneDamagedCopyDoesNotHideTheOthers() throws {
        let temp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: temp) }
        let store = LibraryStore(sessions: temp, connection: "first")
        let first = try store.save(source.item(1, .reply, "One", "Good"), image: nil)
        let second = try store.save(source.item(2, .reply, "Two", "More"), image: nil)
        XCTAssertFalse(try store.entries().incomplete)
        let metadata = store.folder.appendingPathComponent(second.digest).appendingPathComponent("item.json")
        try Data("{".utf8).write(to: metadata)
        let result = try store.entries()
        XCTAssertTrue(result.incomplete)
        XCTAssertEqual(result.items.map(\.id), [first.id])
    }

    @MainActor
    func testReuseAndRemovalThroughDesktopAndServer() async throws {
        guard let binary = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let temp = FileManager.default.temporaryDirectory.appendingPathComponent(suite)
        let project = temp.appendingPathComponent("Sample")
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        defer {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: temp)
        }
        let model = DesktopModel(server: URL(fileURLWithPath: binary),
                                 sessionsDirectory: temp.appendingPathComponent("Sessions"), historyDefaults: defaults)
        model.openProject(project, offline: true)
        try await wait { !model.busy }
        let original = try XCTUnwrap(model.activeChat)
        model.draft = "Summarize"
        let file = SharedExcerpt(id: "1", name: "test.txt", text: "larch-462", sequence: 1)
        try model.commitImport([file.snapshot], for: original)
        model.send()
        try await wait { !model.busy && !model.generating && !model.transcript.messages.isEmpty }
        let origin = try XCTUnwrap(model.libraryOrigins().first)
        let results = try await model.libraryItems(origin)
        let item = try XCTUnwrap(results.first)
        XCTAssertEqual(item.text, "larch-462")
        let store = try model.libraryStore()
        let copy = try store.save(item, image: nil)
        model.startInCurrentProject()
        try await wait { !model.busy && model.activeChat != original }
        let destination = try XCTUnwrap(model.activeChat)
        let snapshot = try copy.snapshot(image: nil)
        model.draft = String(repeating: "x", count: 4090)
        XCTAssertThrowsError(try model.commitImport([snapshot], for: destination))
        XCTAssertTrue(model.annotations.isEmpty)
        XCTAssertEqual(model.draft.count, 4090)
        model.draft = "New question"
        XCTAssertThrowsError(try model.commitImport([snapshot], for: original))
        try model.commitImport([snapshot], for: destination)
        XCTAssertEqual(model.draft, "New question")
        XCTAssertNil(model.annotations.first?.file)
        XCTAssertTrue(model.transcript.messages.isEmpty)
        XCTAssertTrue(model.message.contains(item.text))
        model.deleteConversation(original)
        try await wait { !model.busy }
        XCTAssertFalse(model.libraryOrigins().contains { $0.chat == original })
        XCTAssertEqual(try store.entries().items.first?.text, "larch-462")
        XCTAssertTrue(model.message.contains(item.text))
        try store.delete(copy)
        await model.workspace?.close()
    }

    @MainActor private func wait(_ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(12)
        while !condition() {
            if ContinuousClock.now > deadline { throw ClientError("Desktop Library fixture timed out") }
            try await Task.sleep(for: .milliseconds(50))
        }
    }
}
