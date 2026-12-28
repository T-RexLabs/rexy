import Foundation
import RexyClient
import XCTest

final class ReviewTests: XCTestCase {
    func testProposalSummaryRequiresAnOfflineMoveHeader() {
        let header = #":review-css {"path":"theme.css","selector":".cta","x":0,"y":-8}"#
        XCTAssertEqual(ReviewRequest.offlineCaption(header + "\n\nExample"), "Move .cta by (0, -8) CSS px in theme.css")
        XCTAssertNil(ReviewRequest.offlineCaption(header))
        XCTAssertNil(ReviewRequest.offlineCaption("Explain " + header + "\n\nExample"))
        XCTAssertNil(ReviewRequest.offlineCaption(":review-css {}\n\nExample"))
    }

    func testJumpTargetsAndCountsSkipFileHeaders() {
        let diff = UnifiedDiff("--- a\n+++ b\n@@ -1 +1 @@\n-old\n+new\n@@ -5 +5 @@\n-slow\n+fast")
        XCTAssertEqual(diff.hunks, [2, 5])
        XCTAssertEqual(diff.additions, 2)
        XCTAssertEqual(diff.deletions, 2)
        XCTAssertTrue(diff.hunks.allSatisfy { diff.lines[$0].style == .hunk })
    }

    func testDiffKeepsHeadersInsideHunksAndRestartsNumbers() {
        let diff = UnifiedDiff("""
        --- a/page.css
        +++ b/page.css
        @@ -9,2 +9,2 @@
         context
        --- removed
        +++ added
        --- /dev/null
        +++ b/new
        @@ -0,0 +1 @@
        +hello
        """)
        XCTAssertEqual(diff.additions, 2)
        XCTAssertEqual(diff.deletions, 1)
        XCTAssertEqual(diff.lines[4].old, 10)
        XCTAssertNil(diff.lines[4].new)
        XCTAssertEqual(diff.lines[5].new, 10)
        XCTAssertEqual(diff.lines.last?.new, 1)
    }

    func testOfflineMoveIsReviewedAndConflictingFileIsPreserved() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching rexy-server executable.")
        }
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = root.appendingPathComponent("Project")
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let file = project.appendingPathComponent("main.css")
        let initial = ".hero { color: red; }\n"
        try Data(initial.utf8).write(to: file)
        let server = try await Workspace.connect(binary: URL(fileURLWithPath: path), root: project,
                                                 state: root.appendingPathComponent("state"), offline: true)
        do {
            try await exerciseReview(server, file: file, initial: initial)
        } catch {
            await server.close()
            throw error
        }
        await server.close()
    }

    private func exerciseReview(_ server: Workspace, file: URL, initial: String) async throws {
        let session = UUID().uuidString
        try await server.open(session)
        let move = try XCTUnwrap(SurfaceSelection(tag: "h1", geometry: [100, 120, 400, 60, 1200, 800],
                                               viewport: CGSize(width: 600, height: 400),
                                               offset: CGSize(width: -15, height: 20)))
        let pin = Annotation(tabID: UUID(), surfaceID: UUID(), selection: move, origin: nil)
        for action in ["reject", "conflict", "apply"] {
            let prompt = try ReviewRequest.offlineMove(message: pin.text, path: "main.css", selector: ".hero", selection: move)
            try await server.send(prompt, to: session, propose: true)
            let edit = try await proposal(server, session: session, prompt: prompt)
            let before = try String(contentsOf: file, encoding: .utf8)
            XCTAssertEqual(before, action == "apply" ? "/* changed */\n" : initial)
            XCTAssertTrue(edit.diff.contains("+  translate: -30px 40px;"))
            if action == "conflict" {
                try Data("/* changed */\n".utf8).write(to: file)
            }
            try await server.decide(edit, approve: action != "reject")
            let page = try await server.events(session, after: 0)
            let state = page.edits?.first { $0.id == edit.edit.id }?.state
            let contents = try String(contentsOf: file, encoding: .utf8)
            switch action {
            case "reject":
                XCTAssertEqual(state, .rejected)
                XCTAssertEqual(contents, initial)
            case "conflict":
                XCTAssertEqual(state, .stale)
                XCTAssertEqual(contents, "/* changed */\n")
            default:
                XCTAssertEqual(state, .applied)
                XCTAssertEqual(contents, "/* changed */\n\n.hero {\n  translate: -30px 40px;\n}\n")
            }
        }
    }

    private func proposal(_ server: Workspace, session: String, prompt: Prompt) async throws -> ReviewedEdit {
        var transcript = Transcript()
        for _ in 0..<120 {
            let page = try await server.events(session, after: transcript.cursor)
            XCTAssertEqual(page.mode, "review")
            transcript.receive(page)
            if let source = transcript.messages.first(where: { $0.messageId == prompt.id })?.sequence,
               let edit = page.edits?.first(where: { $0.state == .pending }) {
                let linked = try await server.edits(session, source: source)
                XCTAssertTrue(linked.contains(edit))
                return try await server.review(session, edit: edit)
            }
            try await Task.sleep(for: .milliseconds(50))
        }
        throw ClientError("No edit arrived. \(transcript.messages.compactMap(\.text))")
    }
}
