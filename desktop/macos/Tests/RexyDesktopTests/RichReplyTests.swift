import SwiftUI
import XCTest
@testable import RexyClient
@testable import RexyDesktop

final class RichReplyTests: XCTestCase {
    @MainActor
    func testSourcesKeepWebLinksAndSkipFencedExamples() {
        let sections = ["[Article](https://one.org/read) and https://two.org/page. [Again](https://one.org/read)",
                        "text\nhttps://ignored.org", "\n[File](docs/README.md#L7)"]
        let links = ReplyLinks.sources(sections)
        XCTAssertEqual(links.map(\.title), ["Article", "https://two.org/page"])
        XCTAssertEqual(links.map(\.url.absoluteString), ["https://one.org/read", "https://two.org/page"])
    }

    @MainActor
    func testDestinationsRespectProjectBoundaryAndLine() {
        let root = URL(fileURLWithPath: "/tmp/example")
        let rendered = AssistantText.render("Å [Read](docs/Notes.md#L7) [A](file:///tmp/example/a.txt) src/main.rs:22 [B](file:///tmp/other/b.txt) [Bad](javascript:alert)", fonts: .init(size: 14), root: root)
        XCTAssertEqual(rendered.runs.compactMap { $0.link?.absoluteString },
                       ["rexy-file:/docs/Notes.md#7", "rexy-file:/a.txt", "rexy-file:/src/main.rs#22"])
        XCTAssertEqual(ReplyLinks.route("localhost:3000", root: nil, projectLinks: false)?.absoluteString, "http://localhost:3000")
        XCTAssertNil(ReplyLinks.route("../private.txt", root: root, projectLinks: true))
        XCTAssertNil(ReplyLinks.route("file:///tmp/example/a.txt", root: root, projectLinks: false))
        XCTAssertNil(ReplyLinks.route("https://secret@one.org/page", root: root, projectLinks: true))
    }

    func testInlineImagesAreSeparateFromProseAndCode() throws {
        let url = try XCTUnwrap(URL(string: "https://one.org/a.png"))
        let syntax = "![Photo](https://one.org/a.png)"
        XCTAssertEqual(TranscriptProse.blocks("Before\n\(syntax)\nAfter"), [.text("Before"), .image("Photo", url), .text("After")])
        XCTAssertEqual(TranscriptProse.blocks("`\(syntax)`"), [.text("`\(syntax)`")])
        XCTAssertNil(ReplyImage.thumbnail(Data("No image".utf8)))
    }

    func testBranchingDiagramOrFallback() throws {
        let graph = try XCTUnwrap(Flowchart("flowchart TD\nA[Choose] -->|Yes| B[Apply]\nA -->|No| C[Stop]"))
        XCTAssertEqual(graph.layers, [["A"], ["B", "C"]])
        XCTAssertEqual(graph.labels["B"], "Apply")
        XCTAssertEqual(graph.edges.first?.label, "Yes")
        XCTAssertNil(Flowchart("flowchart TD\nA --> B --> A"))
        XCTAssertNil(Flowchart("graph LR;A --> B; click A callback"))
    }
}
