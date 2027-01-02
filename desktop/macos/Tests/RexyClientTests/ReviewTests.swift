import Foundation
import RexyClient
import XCTest

final class ReviewTests: XCTestCase {
    func testClickAndResizeDoNotRequestAZeroMove() throws {
        let selection = try XCTUnwrap(SurfaceSelection(tag: "a", geometry: [290, 470, 148, 47, 727, 735],
            viewport: CGSize(width: 727, height: 735), offset: .zero))
        func attachment(_ target: SurfaceSelection) -> String {
            Annotation(tabID: UUID(), surfaceID: UUID(), selection: target,
                       origin: URL(string: "http://localhost:3000")).text
        }
        let click = attachment(selection)
        XCTAssertTrue(click.hasSuffix("(290, 470, 148, 47) CSS px."))
        let resize = attachment(selection.resize(corner: 3, by: CGSize(width: 4, height: 2)))
        XCTAssertTrue(resize.hasSuffix("(290, 470, 148, 47). Proposed size → 152 × 49 CSS px."))
        for (text, caption) in [(click, "Selected link"), (resize, "Resize link to 152 × 49 CSS px.")] {
            let legacy = text.replacingOccurrences(of: "148, 47)", with: "148, 47). Proposed offset (0, 0)")
            for input in [text, legacy] {
                let request = try ReviewRequest.proposal(message: input, path: "")
                XCTAssertEqual(ReviewRequest.caption(request.text, offline: false), caption)
                XCTAssertTrue(request.text.hasSuffix(input))
            }
        }
    }

    func testAppliedLineCommentKeepsItsSideInChat() throws {
        let message = "Review site.css · fdc6ff01 · Applied L7\n+.cta{padding:14.5px 24.5px}\nNote: Keep this size."
        let request = try ReviewRequest.proposal(message: message, path: "")
        XCTAssertEqual(ReviewRequest.caption(request.text, offline: false), "Applied L7 · Keep this size.")
        XCTAssertTrue(request.text.hasSuffix(message))
    }

    func testRevisionIdentifiesTheRejectedDiffAndPreservesBothComments() throws {
        let digest = String(repeating: "a", count: 64)
        func summary(_ state: String) throws -> EditSummary {
            let json = """
            {"id":3,"state":"\(state)","digest":"\(digest)","path":"site.css"}
            """
            return try JSONDecoder().decode(EditSummary.self, from: Data(json.utf8))
        }
        let edit = try summary("rejected")
        let feedback = """
        Refine both changes.

        Review site.css · \(digest) · Proposed L5
        +h1{translate:0 -24px}
        Note: Use -16px.

        Review site.css · \(digest) · Proposed L7
        +.cta{padding:14px 36px}
        Note: Use 28px.
        """
        let prompt = try ReviewRequest.revision(of: edit, feedback: feedback)
        XCTAssertTrue(prompt.text.contains("#3 · site.css\nDiff digest: \(digest)"))
        XCTAssertTrue(prompt.text.contains("preview=true"))
        XCTAssertTrue(prompt.text.hasSuffix(feedback))
        XCTAssertEqual(ReviewRequest.caption(prompt.text, offline: false),
                       "Revision of #3\n\nRefine both changes.\n\nProposed L5 · Use -16px.\n\nProposed L7 · Use 28px.")
        XCTAssertNil(ReviewRequest.caption(prompt.text, offline: true))
        XCTAssertThrowsError(try ReviewRequest.revision(of: edit, feedback: " \n"))
        XCTAssertThrowsError(try ReviewRequest.revision(of: edit, feedback: String(repeating: "a", count: 4096)))
        let pending = try summary("pending")
        let alternative = try ReviewRequest.revision(of: pending, feedback: feedback)
        XCTAssertTrue(alternative.text.hasPrefix("Revise pending proposal #3 · site.css\nDiff digest: \(digest)"))
        XCTAssertTrue(alternative.text.contains("preview=true"))
        XCTAssertTrue(alternative.text.contains("original decision open"))
        let numbered = try ReviewRequest.revision(of: pending, feedback:
            "Review #3 · site.css · \(digest) · Proposed L5\n+h1{}\nNote: Try again.")
        XCTAssertEqual(ReviewRequest.caption(numbered.text, offline: false),
                       "Revision of #3\n\nProposed L5 · Try again.")
        XCTAssertEqual(ReviewRequest.caption(alternative.text, offline: false),
                       ReviewRequest.caption(prompt.text, offline: false))
        XCTAssertThrowsError(try ReviewRequest.revision(of: pending, feedback: " "))
        let fresh = try ReviewRequest.revision(of: summary("stale"), feedback: feedback)
        XCTAssertTrue(fresh.text.contains("Preserve intervening changes"))
        XCTAssertEqual(ReviewRequest.caption(fresh.text, offline: false),
                       ReviewRequest.caption(prompt.text, offline: false))
        for state in ["applying", "interrupted"] {
            let other = try summary(state)
            XCTAssertThrowsError(try ReviewRequest.revision(of: other, feedback: feedback))
        }
    }

    func testPlanHandoffUsesSubmittedContextAndStripsActionExamples() throws {
        let note = "http://localhost:3000 · Web <h1> in 727 × 735 · x, y, width, height (107, 253, 512, 109) CSS px.\nNote: Give this headline some breathing room."
        let request = "Keep one line.\n\n" + note
        let sent = request + "\n" + DesktopAction.instructions
        XCTAssertNil(DesktopAction.requestedPage(in: sent))
        XCTAssertNil(DesktopAction.requestedPage(in: note))
        XCTAssertEqual(ReviewRequest.chatCaption(sent), "Keep one line.\n\nGive this headline some breathing room.")
        let proposal = try ReviewRequest.prepare(request: DesktopAction.userText(sent), feedback: "Keep the color.")
        XCTAssertTrue(proposal.text.contains(request))
        XCTAssertTrue(proposal.text.hasSuffix("Keep the color."))
        XCTAssertFalse(proposal.text.contains(DesktopAction.instructions))
        XCTAssertTrue(proposal.text.contains("preview=true"))
        XCTAssertEqual(ReviewRequest.caption(proposal.text, offline: false),
                       "Prepare changes from the last answer\n\nKeep one line.\n\nGive this headline some breathing room.\n\nAdditional instructions: Keep the color.")
        let question = "Why is this crowded? No changes."
        let followUp = try ReviewRequest.prepare(request: question, feedback: "")
        XCTAssertTrue(followUp.text.contains("context from an earlier turn"))
        XCTAssertTrue(followUp.text.hasSuffix(question))
        XCTAssertTrue(followUp.text.contains("Do not apply them."))
        XCTAssertThrowsError(try ReviewRequest.prepare(request: request, feedback: String(repeating: "a", count: 4096)))
    }

    func testReplacementKeepsTheOriginalLocalAndHidesActionExamplesInSavedProposals() throws {
        var item = try XCTUnwrap(SurfaceSelection(tag: "h1", geometry: [0, 0, 100, 40, 600, 400],
                                                  viewport: CGSize(width: 600, height: 400), offset: .zero))
        item.webTargetID = 5
        item.localLabel = "Local heading"
        item.editableText = "Local heading"
        let change = item.replacingText(with: "New \"title\"\nNext line")
        var pin = Annotation(tabID: UUID(), surfaceID: UUID(), selection: change,
                             origin: URL(string: "http://localhost:3000/private?q=hidden"))
        pin.note = "Preserve the size."
        XCTAssertFalse(pin.text.contains("Local heading"))
        XCTAssertFalse(pin.text.contains("hidden"))
        let prompt = try ReviewRequest.proposal(message: pin.text + "\n" + DesktopAction.instructions, path: "")
        XCTAssertEqual(ReviewRequest.caption(prompt.text, offline: false),
                       "Heading → “New \"title\"\nNext line”\nPreserve the size.")
        XCTAssertTrue(prompt.text.contains(DesktopAction.instructions))
        pin.includeLabel = true
        XCTAssertEqual(ReviewRequest.chatCaption(pin.text),
                       "Heading · Local heading → “New \"title\"\nNext line”\nPreserve the size.")
        pin.updatePlacement(change.original)
        XCTAssertFalse(pin.text.contains("Replacement text"))
    }

    func testWorkspaceShortcutRequiresExplicitWebAddress() {
        XCTAssertEqual(DesktopAction.requestedPage(in: "Open localhost:3000 and inspect the hero.")?.absoluteString,
                       "http://localhost:3000")
        XCTAssertEqual(DesktopAction.requestedPage(in: "See https://example.com/hero.")?.path, "/hero")
        for host in ["localhost", "127.0.0.1", "[::1]"] {
            XCTAssertEqual(DesktopAction.requestedPage(in: "Open " + host + "/intro")?.path, "/intro")
        }
        for text in ["http://user:pass@example.com", "file:///tmp/file", "See site.css.",
                     "Project file: site.css\nhttps://example.com", "Hello\n" + DesktopAction.instructions] {
            XCTAssertNil(DesktopAction.requestedPage(in: text))
        }
    }

    func testSelectionShortcutRequiresOneExplicitTargetOnOnePage() {
        let open = "Open http://localhost:3000"
        let request = "Help me refine the homepage CTA. \(open) and select the .cta link in the preview. No file edits yet."
        XCTAssertEqual(DesktopAction.pageRequest(in: request)?.selector, ".cta")
        XCTAssertEqual(DesktopAction.pageRequest(in: open + " and select #Hero.")?.selector, "#Hero")
        XCTAssertEqual(DesktopAction.pageRequest(in: "Select h1 on localhost:3000")?.selector, "h1")
        for suffix in [" but do not select .cta", " and select the main link", " and select .cta:hover",
                       " and select #one and select #two", " and select #one on localhost:4000",
                       "\n\nSelect .cta", "\n" + DesktopAction.instructions] {
            XCTAssertNil(DesktopAction.pageRequest(in: open + suffix)?.selector, suffix)
        }
    }

    func testAppliedRevisionUsesCurrentSourceAndRequiresAnotherPreview() throws {
        let edit = try JSONDecoder().decode(EditSummary.self, from: Data("""
        {"id":5,"state":"applied","digest":"2ad8d159","path":"site.css"}
        """.utf8))
        let feedback = "Adjust the button padding only."
        let prompt = try ReviewRequest.revision(of: edit, feedback: feedback)
        XCTAssertTrue(prompt.text.hasPrefix("Revise applied proposal #5 · site.css\nDiff digest: 2ad8d159\n"))
        XCTAssertTrue(prompt.text.contains("Read the current file"))
        XCTAssertTrue(prompt.text.contains("preview=true"))
        XCTAssertFalse(prompt.text.contains("rejected"))
        XCTAssertEqual(ReviewRequest.caption(prompt.text, offline: false), "Revision of #5\n\n" + feedback)
        let mismatch = prompt.text.replacingOccurrences(of: "Revise applied", with: "Revise rejected")
        XCTAssertNil(ReviewRequest.caption(mismatch, offline: false))
        XCTAssertThrowsError(try ReviewRequest.revision(of: edit, feedback: " "))
    }

    func testLiveProposalShowsTheRequestWithoutChangingItsContents() throws {
        let move = "http://localhost:3000 · Web <h1> in 727 × 735 · x, y, width, height (107, 254, 512, 109). Proposed offset (0, -20) CSS px."
        let note = "Give the headline breathing room. Move it up."
        let message = move + "\nNote: " + note
        for path in ["", "site.css"] {
            let prompt = try ReviewRequest.proposal(message: message, path: path)
            XCTAssertTrue(prompt.text.hasSuffix(message))
            XCTAssertTrue(prompt.text.contains("preview=true"))
            XCTAssertEqual(ReviewRequest.caption(prompt.text, offline: false), note)
            XCTAssertNil(ReviewRequest.caption(prompt.text, offline: true))
            XCTAssertNil(ReviewRequest.caption("Example " + prompt.text, offline: false))
        }
        let plain = try ReviewRequest.proposal(message: move, path: "")
        XCTAssertEqual(ReviewRequest.caption(plain.text, offline: false), "Move heading by (0, -20) CSS px.")
        XCTAssertNil(ReviewRequest.caption("Propose a code change for the annotations below. Hello", offline: false))
    }

    func testLiveProposalTitleSurvivesSwitchAndRespectsManualTitle() throws {
        let sessions = try JSONDecoder().decode([Session].self, from: Data("""
        [{"session":"a","fallbackTitle":"Propose a code change for the annotations below"},
         {"session":"b","title":"Custom title","fallbackTitle":"Propose a code change for the annotations below"}]
        """.utf8))
        let prompt = try ReviewRequest.proposal(message: "Refine the hero section. Keep the design.", path: "")
        var history = ProjectHistory()
        history.record(sessions, active: "a", provider: "chatgpt", firstMessage: prompt.text)
        XCTAssertEqual(history.rows.first?.name, "Refine the hero section")
        history.record(sessions, active: "b", provider: "chatgpt", firstMessage: prompt.text)
        XCTAssertEqual(history.rows.map(\.name), ["Refine the hero section", "Custom title"])
    }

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
        for action in ["reject", "unreadable", "conflict", "apply"] {
            let prompt = try ReviewRequest.offlineMove(message: pin.text, path: "main.css", selector: ".hero", selection: move)
            try await server.send(prompt, to: session, propose: true)
            let edit = try await proposal(server, session: session, prompt: prompt)
            let before = try String(contentsOf: file, encoding: .utf8)
            XCTAssertEqual(before, action == "apply" ? "/* changed */\n" : initial)
            XCTAssertTrue(edit.diff.contains("+  translate: -30px 40px;"))
            XCTAssertEqual(edit.base, .current)
            if action == "unreadable" {
                let binary = Data([0xff, 0xfe])
                try binary.write(to: file)
                let blocked = try await server.review(session, edit: edit.edit)
                XCTAssertEqual(blocked.base, .unavailable)
                XCTAssertEqual(blocked.diff, edit.diff)
                try await server.decide(blocked, approve: false)
                let page = try await server.events(session, after: 0)
                XCTAssertEqual(page.edits?.first?.state, .rejected)
                XCTAssertEqual(try Data(contentsOf: file), binary)
                try Data(initial.utf8).write(to: file)
                continue
            }
            if action == "conflict" {
                try Data("/* changed */\n".utf8).write(to: file)
                let reopened = try await server.review(session, edit: edit.edit)
                XCTAssertEqual(reopened.base, .filesChanged)
                do {
                    try await server.decide(reopened, approve: true)
                    XCTFail("An outdated review must not submit an approval")
                } catch {
                    XCTAssertTrue(error.localizedDescription.contains("Recheck"))
                }
                let unchanged = try await server.events(session, after: 0)
                XCTAssertEqual(unchanged.edits?.first?.state, .pending)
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
