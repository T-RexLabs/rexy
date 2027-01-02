import SwiftUI
import XCTest
@testable import RexyClient
@testable import RexyDesktop

final class RichReplyTests: XCTestCase {
    @MainActor
    func testReplyReuseIsLimitedToOneProjectAndTextSize() throws {
        let cache = ReplyCache()
        let root = URL(fileURLWithPath: "/tmp/example")
        let text = "[Notes](docs/Notes.md)"
        let first = cache.document(text, fonts: .init(size: 14), project: root)
        XCTAssertTrue(first === cache.document(text, fonts: .init(size: 14), project: root))
        XCTAssertEqual(AssistantText.sourceLinks(in: try XCTUnwrap(first.formatted[text])).count, 1)
        let resized = cache.document(text, fonts: .init(size: 16), project: root)
        XCTAssertFalse(first === resized)
        let chat = cache.document(text, fonts: .init(size: 16), project: nil)
        XCTAssertTrue(AssistantText.sourceLinks(in: try XCTUnwrap(chat.formatted[text])).isEmpty)
        cache.reset()
        XCTAssertFalse(chat === cache.document(text, fonts: .init(size: 16), project: nil))
    }

    @MainActor
    func testStreamingHasNoActionOrSourceFooter() {
        let text = "| Site | Value |\n|---|---|\n| [Page](https://one.org/read) | 2 |\n\n```rexy\nmove -12 7\n```"
        let draft = ReplyDocument(text: text, fonts: .init(size: 14), project: nil, streaming: true)
        XCTAssertTrue(draft.sources.isEmpty)
        XCTAssertEqual(draft.blocks.count, 1)
        let reply = ReplyDocument(text: text, fonts: .init(size: 14), project: nil)
        XCTAssertEqual(reply.sources.map(\.title), ["Page"])
        guard case .action(.move(-12, 7)) = reply.blocks.last else { return XCTFail("Missing action") }
    }

    @MainActor
    func testSourcesKeepWebLinksAndSkipFencedExamples() {
        let sections = ["[Article](https://one.org/read) and https://two.org/page. [Again](https://one.org/read)",
                        "text\nhttps://ignored.org", "\n[File](docs/README.md#L7)"]
        let links = ReplyDocument(text: sections.joined(separator: "```"), fonts: .init(size: 14), project: nil).sources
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

    #if !canImport(MermaidRender)
    func testBranchingDiagramOrFallback() throws {
        let graph = try XCTUnwrap(Flowchart("flowchart TD\nA[Choose] -->|Yes| B[Apply]\nA -->|No| C[Stop]"))
        XCTAssertEqual(graph.layers, [["A"], ["B", "C"]])
        XCTAssertEqual(graph.labels["B"], "Apply")
        XCTAssertEqual(graph.edges.first?.label, "Yes")
        XCTAssertNil(Flowchart("flowchart TD\nA --> B --> A"))
        XCTAssertNil(Flowchart("graph LR;A --> B; click A callback"))
    }
    #endif
}

extension RichReplyTests {
    func testRecordedPageTitleWithRedirectAndSimilarLinks() throws {
        let reply = ##"{"source":"web","text":"# Learn Rust - Rust Programming Language\nURL: https://rust-lang.org/learn/\n\n# Wrong\nURL: https://rust-lang.org/tools"}"##
        let titles = Workspace.recordedTitles(reply, fetch: true)
        XCTAssertEqual(titles.count, 1)
        let url = try XCTUnwrap(URL(string: "https://www.rust-lang.org/learn#examples"))
        let source = ReplyLinks.Source(url: url, title: "Source: Rust")
        XCTAssertEqual(source.displayTitle(titles), "Learn Rust - Rust Programming Language")
        XCTAssertEqual(source.url, url)
        let search = #"{"source":"web","text":"Title: Rust tools\nURL: https://rust-lang.org/tools\nHighlights: compiler\n\nTitle: Install Rust\nURL: https://rust-lang.org/install"}"#
        XCTAssertEqual(Workspace.recordedTitles(search, fetch: false).count, 2)
        XCTAssertTrue(Workspace.recordedTitles(search, fetch: true).isEmpty)
        let other = try XCTUnwrap(URL(string: "https://www.rust-lang.org/learn?version=1"))
        XCTAssertEqual(ReplyLinks.Source(url: other, title: "Source: Rust").displayTitle(titles), "www.rust-lang.org/learn")
    }

    func testTableSortIsStableNumericAndReversible() {
        let rows = [["Name", "Price"], ["One", "$12.05"], ["Two", "$2.5"], ["Three", "$2.50"]]
        var sort = ReplySort()
        sort.cycle(1)
        XCTAssertEqual(sort.order(rows), [2, 3, 1])
        XCTAssertEqual(sort.order([["Item", "Cost"], ["A", "2,1"], ["B", "1,95"]]), [2, 1])
        sort.cycle(1)
        XCTAssertEqual(sort.order(rows), [1, 2, 3])
        sort.cycle(0)
        XCTAssertEqual(sort.order(rows), [1, 3, 2])
        sort.cycle(0)
        XCTAssertEqual(sort.order(rows), [2, 3, 1])
        XCTAssertEqual(sort.order([["Item", "Cost"], ["A", "2,1"], ["B", "1,95"]]), [2, 1])
        sort.cycle(0)
        XCTAssertNil(sort.column)
        XCTAssertEqual(sort.order(rows), [1, 2, 3])
        XCTAssertEqual(TranscriptProse.blocks("Name | City\n--- | ---\nA \\| B | Oslo"),
                       [.table([["Name", "City"], ["A | B", "Oslo"]])])
    }

    func testReplyMetricsUseProviderDurationAndTurnElapsedSeparately() throws {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let data = Data("""
        [{"sequence":1,"kind":"assistant","turn_elapsed_ms":8300,"generation":{"duration_ms":2500,"output_tokens":75}},
         {"sequence":2,"kind":"assistant","generation":{"duration_ms":0,"output_tokens":12}},
         {"sequence":3,"kind":"assistant"}]
        """.utf8)
        let replies = try decoder.decode([Event].self, from: data)
        XCTAssertEqual(replies[0].generation?.tokensPerSecond, 30)
        XCTAssertEqual(replies[0].replyMetrics.count, 3)
        XCTAssertEqual(replies[1].replyMetrics, ["12 output tokens"])
        XCTAssertTrue(replies[2].replyMetrics.isEmpty)
    }
}
