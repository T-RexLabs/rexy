import XCTest
@testable import RexyClient
@testable import RexyDesktop

final class ConversationExperienceTests: XCTestCase {
    private func page(_ json: String) throws -> EventPage {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(EventPage.self, from: Data(json.utf8))
    }

    @MainActor
    func testOnlyTheSourceReferenceIsLinkedWhenCodeFollowsOnTheSameLine() throws {
        let input = "The winning rule is `site.css:3 — main h1 { margin-top: 12px; }`."
        let reply = AssistantText.render(input, fonts: .init(size: 14))
        let links = reply.runs.compactMap { run in
            run.link.map { (String(reply[run.range].characters), $0.absoluteString) }
        }
        XCTAssertEqual(links.map(\.0), ["site.css:3"])
        XCTAssertEqual(links.map(\.1), ["rexy-file:/site.css#3"])
        let standalone = AssistantText.render(input, fonts: .init(size: 14), projectLinks: false)
        XCTAssertTrue(AssistantText.sourceLinks(in: standalone).isEmpty)
    }

    func testQueueIsBoundToOneReplyAndUnchangedOutgoingContext() throws {
        var transcript = Transcript()
        let followUp = QueuedFollowUp(source: 1, text: "Next", images: ["one"], access: .readOnly,
                                      model: "test", connection: "account")
        func ready(_ text: String = "Next", images: [String] = ["one"], access: FileAccess = .readOnly,
                   model: String = "test", connection: String = "account") -> Bool {
            followUp.canDeliver(after: transcript, text: text, images: images, access: access,
                                model: model, connection: connection)
        }
        transcript.receive(try page("""
        {"events":[{"kind":"user","sequence":1},{"kind":"suspended","sequence":2}],"through":2,"more":false}
        """))
        XCTAssertFalse(ready())
        transcript.receive(try page("""
        {"events":[{"kind":"assistant","sequence":3}],"through":3,"more":false}
        """))
        XCTAssertTrue(ready())
        XCTAssertFalse(ready("Changed"))
        XCTAssertFalse(ready(images: []))
        XCTAssertFalse(ready(access: .editFiles))
        XCTAssertFalse(ready(model: "other"))
        XCTAssertFalse(ready(connection: "other"))
        transcript.receive(try page("""
        {"events":[{"kind":"user","sequence":4},{"kind":"assistant","sequence":5}],"through":5,"more":false}
        """))
        XCTAssertFalse(ready())
    }

    func testHistoryReflowKeepsFollowingUnlessTheReaderScrolledUp() {
        let bottom = CGRect(x: 0, y: -300, width: 400, height: 900)
        let reflow = CGRect(x: 0, y: -120, width: 400, height: 1300)
        let earlier = reflow.offsetBy(dx: 0, dy: 90)
        XCTAssertTrue(TranscriptPosition.followsLatest(true, previous: bottom, frame: reflow, viewport: 600))
        XCTAssertFalse(TranscriptPosition.followsLatest(true, previous: reflow, frame: earlier, viewport: 600))
        XCTAssertFalse(TranscriptPosition.followsLatest(false, previous: earlier, frame: reflow, viewport: 600))
        XCTAssertTrue(TranscriptPosition.followsLatest(false, previous: earlier, frame: bottom, viewport: 600))
    }

    @MainActor
    func testAlternativeSampleShowsAChangeAndSkipsFileHeaders() {
        let first = UnifiedDiff("--- a\n+++ b\n@@ -1 +1,2 @@\n-Old\n+\n+First Light")
        XCTAssertEqual(ReviewModel.sample(first), "+ First Light")
        let second = UnifiedDiff("@@ -1 +1 @@\n-Old\n+Lake Light")
        XCTAssertEqual(ReviewModel.sample(second), "+ Lake Light")
        XCTAssertEqual(ReviewModel.sample(UnifiedDiff("@@ -1 +0,0 @@\n-Old")), "− Old")
        XCTAssertNil(ReviewModel.sample(UnifiedDiff("--- a\n+++ b")))
    }

    func testLiveProgressDoesNotRequireReplyTextAndPauseOverridesStaleWork() throws {
        let waiting = try page("""
        {"events":[],"through":1,"more":false,"activity":{"work":{"step":"waiting_for_model"}}}
        """)
        XCTAssertEqual(waiting.progress, "Waiting for a response")
        let working = try page("""
        {"events":[],"through":1,"more":false,"activity":{"work":{"step":"tool","name":"workspace.search"}}}
        """)
        XCTAssertEqual(working.progress, "Searching the project")
        let paused = try page("""
        {"events":[],"through":1,"more":false,"paused":true,"draft":"partial","conversation":{"waiting":1}}
        """)
        XCTAssertNil(paused.progress)
        let idle = try page("""
        {"events":[],"through":1,"more":false,"activity":{"records":[]},"conversation":{"waiting":0}}
        """)
        XCTAssertNil(idle.progress)
    }

    @MainActor
    func testOutOfOrderReadsMatchTheRightFileAndOutcomeAcrossPages() throws {
        var transcript = Transcript()
        transcript.receive(try page("""
        {"events":[],"through":2,"more":true,"activity":{"tool_calls":[
          {"id":"a","name":"workspace.read","label":"Read index.html"},
          {"id":"b","name":"workspace.read","label":"Read site.css"}]}}
        """))
        let results = try page("""
        {"through":4,"more":false,"events":[
          {"sequence":3,"kind":"tool","name":"workspace.read","outcome":"succeeded"},
          {"sequence":4,"kind":"tool","name":"workspace.read","outcome":"succeeded"}],
         "activity":{"records":[
          {"sequence":3,"kind":"tool","call_id":"b","name":"workspace.read","outcome":"failed","summary":"Missing file"},
          {"sequence":4,"kind":"tool","call_id":"a","name":"workspace.read","outcome":"succeeded","summary":"Line 1"}]}}
        """)
        transcript.receive(results)
        transcript.receive(results)
        let reads = try XCTUnwrap(transcript.rows.first?.operations)
        XCTAssertEqual(reads.map(\.operationTitle), ["Read site.css", "Read index.html"])
        XCTAssertEqual(reads.map(\.toolSummary), ["Missing file", "Line 1"])
        XCTAssertEqual(ActivityRow.summary(reads), "2 actions · 1 failed")
    }

    @MainActor
    func testUnknownOutcomeAndUnlabelledReadsDoNotClaimDistinctFiles() throws {
        let results = try page("""
        {"through":3,"more":false,"events":[
          {"sequence":1,"kind":"tool","name":"workspace.read","outcome":"succeeded"},
          {"sequence":2,"kind":"tool","name":"workspace.read","outcome":"succeeded"},
          {"sequence":3,"kind":"tool","name":"workspace.read","outcome":"unknown"}]}
        """)
        XCTAssertEqual(ActivityRow.summary(Array(results.events.prefix(2))), "2 file reads")
        XCTAssertEqual(ActivityRow.summary(results.events), "3 actions · 1 unconfirmed")
    }
}

extension ConversationExperienceTests {
    @MainActor
    func testMissingFilesAndSelectorsKeepCodeStyleWithoutFileActions() throws {
        let input = "Compare `site.css:3`, `mobile.css` and `h1.title`. See `https://example.com`."
        let paragraph = AssistantText.render(input, fonts: .init(size: 14))
        let file = try XCTUnwrap(WorkspaceReference.link("site.css:3"))
        let checked = AssistantText.checkLinks(in: paragraph, available: [file])
        XCTAssertEqual(AssistantText.sourceLinks(in: checked), [file])
        XCTAssertEqual(checked.runs.compactMap { $0.link?.host }, ["example.com"])
        for word in ["h1.title", "mobile.css"] {
            let code = try XCTUnwrap(checked.range(of: word))
            XCTAssertNil(checked[code].link)
            XCTAssertNil(checked[code].underlineStyle)
            XCTAssertNotNil(checked[code].font)
        }
    }

    func testListPresentationPreservesNumberingAndSurroundingProse() {
        let items = TranscriptProse.list("9. Check the box\n10. Check `main`")
        XCTAssertEqual(items?.map(\.marker), ["9.", "10."])
        XCTAssertEqual(items?.last?.text, "Check `main`")
        XCTAssertEqual(TranscriptProse.list("- One\n* Two")?.map(\.text), ["One", "Two"])
        XCTAssertNil(TranscriptProse.list("Check both\n- One\n- Two"))
        XCTAssertNil(TranscriptProse.list("1. One\n   continuation\n2. Two"))
    }
}
