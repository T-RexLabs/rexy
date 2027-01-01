import SwiftUI
import XCTest
@testable import RexyClient
@testable import RexyDesktop

final class InteractiveReplyTests: XCTestCase {
    let choice = #"{"question":"Which?","options":["Weekly","Monthly"]}"#

    func testChoiceHasOnlyVisibleOptionsAndNoCommand() throws {
        let single = try XCTUnwrap(ReplyChoice.parse(choice))
        XCTAssertNil(single.answer([]))
        XCTAssertNil(single.answer([0, 1]))
        XCTAssertNil(single.answer([2]))
        XCTAssertEqual(single.answer([1]), "Monthly")
        let multi = try XCTUnwrap(ReplyChoice.parse(String(choice.dropLast()) + #","multiple":true}"#))
        XCTAssertEqual(multi.answer([1, 0]), "Weekly, Monthly")
        XCTAssertNil(ReplyChoice.parse(String(choice.dropLast()) + #","action":"submit"}"#))
        XCTAssertNil(ReplyChoice.parse(choice.replacingOccurrences(of: "Monthly", with: "WEEKLY")))
        XCTAssertNil(ReplyChoice.parse(choice.replacingOccurrences(of: "Monthly", with: "hidden\\ncommand")))
        XCTAssertNil(ReplyChoice.parse(choice + String(repeating: " ", count: 4096)))
    }

    @MainActor
    func testInteractiveCardsRequireFinishedResponse() {
        let body = "```choice\n\(choice)\n"
        func block(_ text: String, streaming: Bool = false, page: Bool = false) -> ReplyDocument.Block? {
            ReplyDocument(text: text, fonts: .init(size: 14), project: nil, streaming: streaming, pageLinks: page).blocks.first
        }
        guard case .code = block(body), case .choice = block(body + "```"),
              case .plainCode = block(body + "```", streaming: true),
              case .code = block(body + "```", page: true),
              case .code = block("```rexy\nrefresh"),
              case .code = block("```details\nTitle\n```"),
              case .detail(let detail) = block("```details\nProof\n[Check](other.md)\n```") else {
            return XCTFail("Incomplete or ineligible output should remain inert.")
        }
        XCTAssertEqual(detail.title, "Proof")
        XCTAssertEqual(detail.text, "[Check](other.md)")
    }

    @MainActor
    func testDraftAndSelectionsAreScopedToOneConversation() throws {
        let model = DesktopModel()
        let anchor = ReplyAnchor(message: 4, block: 1)
        let state = model.replyCache.selection(at: anchor)
        state.indices = [0]
        for size in [14.0, 18.0] {
            _ = model.replyCache.document("Hello", fonts: .init(size: size), project: nil)
        }
        XCTAssertEqual(model.replyCache.selection(at: anchor).indices, [0])
        XCTAssertTrue(model.replyCache.selection(at: ReplyAnchor(message: 6, block: 1)).indices.isEmpty)
        model.replyCache.reset()
        XCTAssertTrue(model.replyCache.selection(at: anchor).indices.isEmpty)
        model.draft = "Existing text"
        XCTAssertTrue(model.appendReplyText("Weekly"))
        XCTAssertEqual(model.draft, "Existing text\nWeekly")
        XCTAssertFalse(model.appendReplyText(String(repeating: "å", count: 2050)))
        XCTAssertEqual(model.draft, "Existing text\nWeekly")
        XCTAssertTrue(model.transcript.messages.isEmpty)
    }

    func testAlternativeDiagramsPreserveAllStatementsOrFallBack() async throws {
        let d2 = try XCTUnwrap(AlternateDiagram.drawing("d2", "Client -> Service: Request\nService -> Storage"))
        let uml = try XCTUnwrap(AlternateDiagram.drawing("plantuml",
            "@startuml\nClient -> Server: Request\nServer --> Client: Reply\n@enduml"))
        let dot = try XCTUnwrap(DotEdges.drawing(#"digraph { A -> B [label="ready"] }"#))
        XCTAssertTrue(d2.contains("Request"))
        XCTAssertTrue(uml.contains("p1-->>p0: Reply"))
        XCTAssertTrue(dot.contains("|ready|"))
        XCTAssertNil(AlternateDiagram.drawing("d2", "Client -> Service\nService: {shape: storage}"))
        XCTAssertNil(AlternateDiagram.drawing("puml", "@startuml\n!include x\nA -> B: yes\n@enduml"))
        XCTAssertNil(AlternateDiagram.drawing("plantuml", "@startuml\nA -> B: omitted end"))
        XCTAssertNil(DotEdges.drawing(#"digraph { A -> B [label="ready", color=red] }"#))
        #if canImport(MermaidRender)
        for graph in [d2, uml, dot] {
            let drawing = await MermaidPreview.shared.drawing(graph)
            XCTAssertTrue(drawing?.pdf.starts(with: Data("%PDF".utf8)) == true)
        }
        #endif
    }

    @MainActor
    func testGalleryRequiresAdjacentPhotosAndKeepsLocalFilesScoped() throws {
        let project = URL(fileURLWithPath: "/tmp/example")
        let text = """
        ![A](one.png)
        ![B](two.png)

        [Sound](sample.wav)
        [Document](read.pdf)

        ## More
        ![Web](https://example.org/a.png)
        ![Remote](https://example.org/b.png)
        """
        let doc = ReplyDocument(text: text, fonts: .init(size: 14), project: project)
        guard doc.blocks.count == 5,
              case .gallery(let files) = doc.blocks[0], case .resource(let audio) = doc.blocks[1],
              case .resource(let pdf) = doc.blocks[2], case .gallery(let remote) = doc.blocks[4] else {
            return XCTFail("Expected two galleries separated by document links and a heading")
        }
        XCTAssertEqual(doc.headings.map(\.id), [3])
        XCTAssertEqual(files.map(\.title), ["A", "B"])
        XCTAssertEqual(audio.kind, .audio)
        XCTAssertEqual(pdf.kind, .pdf)
        XCTAssertNil(audio.resolve(project: project, current: nil))
        XCTAssertNil(audio.resolve(project: project, current: project.appendingPathComponent("moved")))
        XCTAssertNil(ReplyResource.parse("[Track](sample.wav)", project: nil))
        XCTAssertEqual(remote.map(\.url.host), ["example.org", "example.org"])
        XCTAssertEqual(ReplyResource.parse("[Track](https://example.org/sound.mp3)", project: project)?.kind, .website)
    }

    @MainActor
    func testEquationsPreserveUnsupportedSource() throws {
        let text = "$$E = mc^2$$\n\n```math\n\\alpha_{12} \\leq 3\n```\n\n```latex\n\\frac{1}{2}\n```"
        let doc = ReplyDocument(text: text, fonts: .init(size: 14), project: nil)
        guard doc.blocks.count == 3, case .equation(let power) = doc.blocks[0],
              case .equation(let index) = doc.blocks[1], case .code(_, let raw) = doc.blocks[2] else {
            return XCTFail("Unsupported equations must fall back to source.")
        }
        XCTAssertEqual(power.source, "E = mc^2")
        XCTAssertEqual(String(index.display.characters), "α12 ≤ 3")
        XCTAssertEqual(raw, "\\frac{1}{2}\n")
        XCTAssertNil(ReplyEquation("x^", size: 14))
        XCTAssertNil(ReplyEquation("x^{a_b}", size: 14))
        XCTAssertNil(ReplyEquation("\\input{ignored}", size: 14))
    }

    @MainActor
    func testOnlyExactChartJSONOffersPreviewAlongsideSource() {
        let series = #"{"type":"bar","title":"Test","data":[{"label":"A","value":2}]}"#
        func first(_ json: String) -> ReplyDocument.Block? {
            ReplyDocument(text: "```json\n\(json)\n```", fonts: .init(size: 14), project: nil).blocks.first
        }
        guard case .chartSource(_, let source) = first(series),
              case .code = first(series.replacingOccurrences(of: "2", with: #"2,"extra":1"#)),
              case .code = first(choice) else { return XCTFail("Only chart data should offer a preview") }
        XCTAssertEqual(source, series + "\n")
    }

    func testChartLimitsAndSortedTableRoundTrip() throws {
        let data = #"{"type":"area","title":"Sample","data":[{"label":"A","value":12},{"label":"B","value":-3}]}"#
        XCTAssertEqual(ReplySeries.parse(data)?.type, .area)
        XCTAssertEqual(ReplySeries.parse(data.replacingOccurrences(of: "area", with: "point"))?.type, .point)
        XCTAssertNil(ReplySeries.parse(data.replacingOccurrences(of: "Sample", with: " ")))
        XCTAssertNil(ReplySeries.parse(data.replacingOccurrences(of: "12", with: "1e90")))
        let rows = [["Name", "Value"], ["**A**", "11"], ["B | C", "2"]]
        var sort = ReplySort()
        sort.cycle(1)
        XCTAssertEqual(TranscriptProse.blocks(sort.markdown(rows)), [.table([rows[0], rows[2], rows[1]])])
        XCTAssertEqual(rows[1][1], "11")
    }

    @MainActor
    func testDiffStaysSelectableAndInert() {
        let source = "@@ -1 +1 @@\n-old\n+new\n"
        let lines = FencedCode.displayLines(source)
        let diff = FencedCode.rendered(lines[...], syntax: nil, diff: true)
        XCTAssertEqual(String(diff.characters), String(source.dropLast()))
        XCTAssertEqual(diff.runs.count, 3)
    }
}
