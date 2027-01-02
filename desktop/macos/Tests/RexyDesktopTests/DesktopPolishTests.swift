import AppKit
import XCTest
@testable import RexyClient
@testable import RexyDesktop

@MainActor
final class DesktopPolishTests: XCTestCase {
    func testGraphUsesOnlyMembersAndCombinesEdges() {
        var root = LibraryItem.note("Index")
        let page = PageProperties()
        root.page = page
        var item = LibraryItem.note("Topic", text: "[Index](\(page.filename))")
        let topic = PageProperties(parent: page.id)
        item.page = topic
        root.text = "[Topic](\(topic.filename)) [Self](\(page.filename)) [Outside](\(UUID()).md)"
        let tree = PageTree([root, item])
        let edges = PageNeighbour.connections(tree, around: page.id)
        XCTAssertEqual(edges.map(\.id), [topic.id])
        XCTAssertEqual(edges.first?.relations, ["Subpage", "Links to", "Linked from"])
        XCTAssertEqual(PageNeighbour.connections(tree, around: topic.id).first?.relations.first, "Parent")
        XCTAssertTrue(PageNeighbour.connections(tree, around: UUID()).isEmpty)
    }

    func testNativeBlocksAndFallback() async throws {
        let dot = "digraph { Input -> Queue -> Output; Queue -> Log }"
        let chart = #"{"type":"bar","title":"Weekly","data":[{"label":"A","value":2},{"label":"B","value":5}]}"#
        let text = """
        - [ ] Review changes
        - [x] Run tests

        ```dot
        \(dot)
        ```

        ```chart
        \(chart)
        ```

        [Reference](https://example.org)
        """
        let doc = ReplyDocument(text: text, fonts: .init(size: 14), project: nil)
        guard doc.blocks.count == 4, case .checklist(let list) = doc.blocks[0],
              case .dot(let source, let drawing) = doc.blocks[1],
              case .plot(let series, _) = doc.blocks[2], case .resource(let web) = doc.blocks[3]
        else { return XCTFail("Expected interactive blocks") }
        XCTAssertEqual(list.map(\.checked), [false, true])
        XCTAssertEqual(source.trimmingCharacters(in: .newlines), dot)
        XCTAssertEqual(series.data.last?.value, 5)
        XCTAssertEqual(web.url.host, "example.org")
        #if canImport(MermaidRender)
        let rendered = await MermaidPreview.shared.drawing(drawing)
        XCTAssertNotNil(rendered)
        #endif
        XCTAssertNil(DotEdges.drawing("graph { A -- B; C [label=<b>] }"))
        XCTAssertNil(ReplySeries.parse(chart.replacingOccurrences(of: "\"B\"", with: "\"A\"")))
        XCTAssertNil(ReplyChecklist.Entry.parse("- [ ] Good\nAnd more"))
        let invalid = ReplyDocument(text: "```dot\ndigraph { A -> B [color=red] }\n```", fonts: .init(size: 14), project: nil)
        guard case .code = invalid.blocks.first else { return XCTFail("Unsupported DOT must stay readable") }
    }

    func testPreviewConfinedToCurrentProject() throws {
        let files = FileManager.default
        let base = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let folder = base.appendingPathComponent("project")
        try files.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: base) }
        let pdf = folder.appendingPathComponent("guide.pdf")
        try Data().write(to: pdf)
        let card = try XCTUnwrap(ReplyResource.parse("[Guide](guide.pdf)", project: folder))
        XCTAssertNotNil(card.resolve(project: folder, current: folder))
        XCTAssertNil(card.resolve(project: folder, current: base))
        let outside = base.appendingPathComponent("other.pdf")
        try files.moveItem(at: pdf, to: outside)
        try files.createSymbolicLink(at: pdf, withDestinationURL: outside)
        XCTAssertNil(card.resolve(project: folder, current: folder))
        XCTAssertNil(ReplyResource.parse("[Run](javascript:alert)", project: folder))
        XCTAssertNil(ReplyResource.parse("[Guide](guide.pdf)", project: nil))
    }

    func testPreviewTypesAndImageDecoding() async throws {
        let project = FileManager.default.temporaryDirectory
        let image = project.appendingPathComponent(UUID().uuidString + ".png")
        defer { try? FileManager.default.removeItem(at: image) }
        let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 16, pixelsHigh: 8,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 32))
        try XCTUnwrap(bitmap.representation(using: .png, properties: [:])).write(to: image)
        let preview = await ReplyImage.localThumbnail(image)
        XCTAssertEqual(preview?.width, 16)
        try Data("invalid".utf8).write(to: image)
        let invalid = await ReplyImage.localThumbnail(image)
        XCTAssertNil(invalid)
        XCTAssertEqual(ReplyResource.parse("![Image](test.png)", project: project)?.kind, .photo)
        XCTAssertEqual(ReplyResource.parse("[Demo](sample.mp4)", project: project)?.kind, .movie)
        XCTAssertEqual(ReplyResource.parse("[Deck](demo.pptx)", project: project)?.kind, .document)
        XCTAssertEqual(ReplyResource.parse("[Link](https://example.org/demo.mp4)", project: project)?.kind, .website)
        XCTAssertNil(ReplyResource.parse("[App](test.app)", project: project))
    }

    func testRemovingActiveProjectPreservesFolderAndHistory() async throws {
        guard let server = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        _ = NSApplication.shared
        let files = FileManager.default
        let key = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: key))
        let base = files.temporaryDirectory.appendingPathComponent(key)
        let folder = base.appendingPathComponent("project")
        try files.createDirectory(at: folder, withIntermediateDirectories: true)
        defer {
            defaults.removePersistentDomain(forName: key)
            try? files.removeItem(at: base)
        }
        let original = folder.appendingPathComponent("note.md")
        try Data("keep".utf8).write(to: original)
        let model = DesktopModel(server: URL(fileURLWithPath: server), sessionsDirectory: base.appendingPathComponent("sessions"), historyDefaults: defaults)
        func waitForConnection() async throws {
            for _ in 0..<200 {
                if !model.connecting { return }
                try await Task.sleep(for: .milliseconds(50))
            }
            throw ClientError("Project switch timed out")
        }
        model.openProject(folder, offline: true)
        try await waitForConnection()
        let root = try XCTUnwrap(model.root)
        let session = try XCTUnwrap(model.sessionID)
        XCTAssertTrue(model.canRemoveProject(root))
        model.tabs.newTerminal(in: root)
        let group = model.tabs
        XCTAssertTrue(group.hasTerminal)
        model.removeProject(root)
        try await waitForConnection()
        let chats = try XCTUnwrap(model.root)
        XCTAssertFalse(group.hasTerminal)
        XCTAssertTrue(model.isChats(chats))
        XCTAssertFalse(model.canRemoveProject(chats))
        XCTAssertFalse(model.recent.contains(root))
        XCTAssertTrue(model.projects[root.path]?.removedFromSidebar == true)
        XCTAssertEqual(try String(contentsOf: original, encoding: .utf8), "keep")
        model.openProject(folder, offline: true, requested: session)
        try await waitForConnection()
        XCTAssertEqual(model.sessionID, session)
        XCTAssertEqual(model.sortedProjects.first, root)
        XCTAssertEqual(model.sortedProjects.last, chats)
    }
}
