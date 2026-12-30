import AppKit
import PDFKit
import XCTest
@testable import RexyDesktop

final class MermaidTests: XCTestCase {
    private static let handshake = """
    sequenceDiagram
        participant C as Client
        participant S as Server

        Note over C: CLOSED
        Note over S: LISTEN
        C->>S: 1. SYN (Seq=100)
        Note over C: SYN-SENT
        S->>C: 2. SYN-ACK (Seq=300, Ack=101)
        Note over S: SYN-RECEIVED
        C->>S: 3. ACK (Seq=101, Ack=301)
        Note over C: ESTABLISHED
        Note over S: ESTABLISHED

        C->>S: Application Data
        S->>C: Acknowledgment

    """

    @MainActor
    func testClosedFencesPreserveBothSourcesAndOnlyRenderWhenComplete() throws {
        let first = Self.handshake.replacingOccurrences(of: "\n", with: "\r\n")
        let second = "flowchart LR\nA-->B\n"
        let message = "``` Mermaid  \r\n" + first + "```\n\n```mermaid\n" + second
        let stream = ReplyDocument(text: message, fonts: .init(size: 14), project: nil, streaming: true)
        guard case .diagram(let closed) = stream.blocks.first, case .plainCode = stream.blocks.last else {
            return XCTFail("Only the complete fence should draw")
        }
        XCTAssertEqual(closed, first)
        XCTAssertEqual(FencedCode.displayLines(closed), FencedCode.displayLines(Self.handshake))
        let reply = ReplyDocument(text: message + "```", fonts: .init(size: 14), project: nil)
        let sources = reply.blocks.compactMap { block -> String? in
            if case .diagram(let source) = block { return source }
            return nil
        }
        XCTAssertEqual(sources, [first, second])
        XCTAssertTrue(reply.sources.isEmpty)
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        for source in sources {
            XCTAssertTrue(CopyCodeButton.copy(source, to: board))
            XCTAssertEqual(board.string(forType: .string)?.utf8.map { $0 }, Array(source.utf8))
        }
    }

    #if canImport(MermaidRender)
    func testHandshakeRetainsParticipantNamesMessagesAndStateNotes() async throws {
        let renderer = MermaidPreview()
        let result = await renderer.drawing(Self.handshake)
        let drawing = try XCTUnwrap(result)
        XCTAssertEqual(drawing.title, "Sequence diagram")
        XCTAssertTrue((1...1920).contains(drawing.thumbnail.width))
        XCTAssertTrue((1...1040).contains(drawing.thumbnail.height))
        XCTAssertTrue(drawing.description.contains("SYN-ACK"))
        let pdf = try XCTUnwrap(PDFDocument(data: drawing.pdf))
        let page = try XCTUnwrap(pdf.page(at: 0))
        let text = try XCTUnwrap(page.string)
        for label in ["Client", "Server", "SYN-SENT", "SYN-ACK", "SYN-RECEIVED", "Ack=301", "Application Data", "Acknowledgment"] {
            XCTAssertTrue(text.contains(label), "Missing \(label) in \(text)")
        }
        XCTAssertEqual(text.components(separatedBy: "ESTABLISHED").count, 3)
        let again = await renderer.drawing(Self.handshake)
        XCTAssertTrue(again === drawing)
    }

    func testDiagramLinksCannotBecomeClickableActions() async throws {
        let source = "flowchart LR\nA --> B\nclick A \"https://example.org/\""
        let drawing = await MermaidPreview().drawing(source)
        let result = try XCTUnwrap(drawing)
        let page = try XCTUnwrap(PDFDocument(data: result.pdf)?.page(at: 0))
        XCTAssertTrue(page.annotations.isEmpty)
    }

    func testOtherFamiliesAndFallbacksAreIndependent() async throws {
        let renderer = MermaidPreview()
        for source in ["notADiagram\nA", "flowchart TD\nA -->", String(repeating: "A", count: 16_385)] {
            let drawing = await renderer.drawing(source)
            XCTAssertNil(drawing)
        }
        for source in ["flowchart TD\nA[Choose] -->|Yes| B[Apply]\nA -->|No| C[Stop]",
                       "flowchart LR\nA --> B --> A", "stateDiagram-v2\n[*] --> Ready\nReady --> [*]",
                       "classDiagram\nCat --|> Animal", "erDiagram\nTEAM ||--o{ MEMBER : includes",
                       "pie\n\"Done\" : 2\n\"Open\" : 4"] {
            let drawing = await renderer.drawing(source)
            XCTAssertNotNil(drawing, source)
        }
    }
    #endif
}
