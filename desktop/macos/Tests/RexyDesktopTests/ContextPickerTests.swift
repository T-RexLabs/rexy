import AppKit
import RexyClient
import XCTest
@testable import RexyDesktop

final class ContextPickerTests: XCTestCase {
    let source = LibraryOrigin(chat: SidebarChat(url: URL(fileURLWithPath: "/sample"), id: "session", connection: "offline"),
                               project: "Sample", title: "Hidden chat title")

    func testReviewedCopiesAreIndependentAndExcludePrivateContent() throws {
        var selection = try XCTUnwrap(SurfaceSelection(tag: "a", geometry: [80,80,100,30,600,400],
            viewport: CGSize(width: 600, height: 400), offset: .zero))
        selection.localLabel = "Hidden text"
        selection.webTargetID = 1
        selection.editableText = selection.localLabel
        var pin = Annotation(tabID: UUID(), surfaceID: UUID(), selection: selection.replacingText(with: "Reviewed title"),
                             origin: URL(string: "https://example.org/hidden?token=hidden"))
        pin.note = "Change the title"
        let browser = try XCTUnwrap(LibraryItem.snapshot(of: pin, in: source))
        XCTAssertEqual(browser.sourceKind, .browser)
        XCTAssertEqual(browser.text, pin.text)
        XCTAssertTrue(browser.text.contains("Reviewed title"))
        XCTAssertFalse(String(decoding: try JSONEncoder().encode(browser), as: UTF8.self).localizedCaseInsensitiveContains("hidden"))
        pin.includeLabel = true
        let labelled = try XCTUnwrap(LibraryItem.snapshot(of: pin, in: source))
        XCTAssertTrue(labelled.text.contains("Hidden text"))
        XCTAssertNotEqual(labelled.id, browser.id)

        var output = try XCTUnwrap(Annotation.terminal(tabID: UUID(), title: "Test", selection: true, text: "Private\nShip"))
        output.editTerminalText("Ship\nGreen")
        output.note = "Verify build"
        let terminal = try XCTUnwrap(LibraryItem.snapshot(of: output, in: source))
        XCTAssertEqual(terminal.text, output.text)
        XCTAssertTrue(terminal.text.contains("> Ship\n> Green"))
        XCTAssertFalse(terminal.text.contains("Private"))
        XCTAssertNil(LibraryItem.snapshot(of: Annotation(tabID: UUID(), control: "Other"), in: source))
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = LibraryStore(sessions: directory, connection: "test")
        let filing = LibraryFiling(groups: [], base: nil)
        for copy in [terminal, browser] {
            _ = try filing.file(copy, in: store)
            let reopened = try XCTUnwrap(store.entry(copy.digest))
            XCTAssertEqual(reopened.ownership, .saved)
            XCTAssertEqual(reopened.sourceKind, copy.sourceKind)
            XCTAssertEqual(reopened.projectID, source.projectID)
            XCTAssertEqual(reopened.availability([]), .local)
            let annotation = try reopened.snapshot(image: nil).annotation
            XCTAssertTrue(annotation.text.contains(copy.text))
            XCTAssertNil(annotation.file)
            XCTAssertNil(annotation.surfaceID)
            XCTAssertNil(annotation.selection)
        }
        XCTAssertEqual(try store.entries().items.count, 2)
    }

    func testProjectCopyDoesNotChangeSourceAndRejectsEscapingLinks() async throws {
        let manager = FileManager.default
        let base = manager.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? manager.removeItem(at: base) }
        let folder = base.appendingPathComponent("project")
        try manager.createDirectory(at: folder.appendingPathComponent("docs"), withIntermediateDirectories: true)
        let root = Workspace.projectRoot(folder)
        let file = root.appendingPathComponent("docs/file.txt")
        let other = base.appendingPathComponent("outside.txt")
        for url in [file, other, root.appendingPathComponent("private.pem")] {
            try Data("Keep this".utf8).write(to: url)
        }
        let index = try await ContextSource.projectFiles(root)
        XCTAssertEqual(index.entries.map(\.name), ["file.txt"])
        XCTAssertThrowsError(try ContextSource.resolve("private.pem", in: root))
        XCTAssertThrowsError(try ContextSource.resolve("../outside.txt", in: root))
        let source = ContextSource.file("docs/file.txt")
        var copy = try await source.projectCopy(root: root, images: false, pathOnly: false)
        copy.file.edits[0] = "New excerpt"
        XCTAssertTrue(copy.file.annotation.text.contains("docs/file.txt"))
        XCTAssertTrue(copy.file.annotation.text.contains("New excerpt"))
        XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), "Keep this")
        try manager.removeItem(at: file)
        try manager.createSymbolicLink(at: file, withDestinationURL: other)
        do {
            try await copy.validate(root: root, reader: nil)
            XCTFail("The project file was replaced with a link.")
        } catch { XCTAssertTrue(error is ClientError) }
    }
}
