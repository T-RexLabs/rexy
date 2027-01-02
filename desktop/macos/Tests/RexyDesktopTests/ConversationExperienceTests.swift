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

    @MainActor
    func testSteeredOperationsUseTheLedgerIDAndDistinguishSkippedActionsFromFailures() throws {
        var transcript = Transcript()
        transcript.receive(try page("""
        {"through":5,"more":false,"events":[
          {"sequence":3,"kind":"tool","name":"workspace.read","outcome":"failed"},
          {"sequence":4,"kind":"tool","name":"workspace.edit","outcome":"succeeded","edit_diff_id":8},
          {"sequence":5,"kind":"tool","name":"workspace.read","outcome":"failed"}],
         "activity":{"records":[
          {"sequence":3,"kind":"tool","name":"workspace.read","outcome":"failed","summary":"Skipped after your correction"}]}}
        """))
        let operations = try XCTUnwrap(transcript.rows.first?.operations)
        XCTAssertEqual(operations.compactMap(\.editDiffId), [8])
        XCTAssertEqual(ActivityRow.summary([operations[0]]), "Skipped after your correction")
        XCTAssertEqual(ActivityRow.summary(operations), "3 actions · 1 skipped · 1 failed")
    }

    @MainActor
    func testControlHistoryDistinguishesApprovalFromCancellation() throws {
        var transcript = Transcript()
        transcript.receive(try page("""
        {"through":2,"more":false,"events":[
          {"sequence":1,"kind":"tool","name":"desktop.set_checkbox","outcome":"succeeded"},
          {"sequence":2,"kind":"tool","name":"desktop.set_checkbox","outcome":"failed"}],
         "activity":{"records":[
          {"sequence":2,"kind":"tool","name":"desktop.set_checkbox","outcome":"failed","summary":"checkbox cancelled"}]}}
        """))
        let operations = try XCTUnwrap(transcript.rows.first?.operations)
        XCTAssertEqual(ActivityRow.summary([operations[0]]), "Verified checkbox state")
        XCTAssertEqual(ActivityRow.summary([operations[1]]), "Checkbox request cancelled")
    }

    func testBackgroundActivityDistinguishesWaitingPausedFailedReviewAndFinished() throws {
        let waiting = try page(#"{"through":2,"more":false,"events":[],"conversation":{"waiting":1}}"#)
        XCTAssertEqual(ChatWork.status(waiting, failure: false), .running)
        XCTAssertEqual(ChatWork.status(waiting, failure: true), .failed)
        let paused = try page(#"{"through":4,"more":false,"events":[],"paused":true}"#)
        XCTAssertEqual(ChatWork.status(paused, failure: true), .paused)
        let pending = try page("""
        {"through":6,"more":false,"events":[],"edits":[{"id":1,"path":"index.html","digest":"sample","state":"pending"}]}
        """)
        XCTAssertEqual(ChatWork.status(pending, failure: false), .review)
        let done = try page(#"{"through":9,"more":false,"events":[]}"#)
        XCTAssertEqual(ChatWork.status(done, failure: false), .finished)
    }

    func testSteeringRequiresANewConfirmedPauseOfTheSameTurn() throws {
        var transcript = Transcript()
        transcript.receive(try page("""
        {"events":[{"kind":"suspended","sequence":1,"reason":"user_paused"}],"through":1,"more":false}
        """))
        XCTAssertEqual(SteeringCheckpoint.check(transcript, after: 1, paused: true), .waiting)
        transcript.receive(try page("""
        {"events":[{"kind":"suspended","sequence":2,"reason":"user_paused"}],"through":2,"more":false}
        """))
        XCTAssertEqual(SteeringCheckpoint.check(transcript, after: 1, paused: false), .waiting)
        XCTAssertEqual(SteeringCheckpoint.check(transcript, after: 1, paused: true), .ready)
        transcript.receive(try page("""
        {"events":[{"kind":"suspended","sequence":3,"reason":"provider_unavailable"}],"through":3,"more":false}
        """))
        XCTAssertEqual(SteeringCheckpoint.check(transcript, after: 2, paused: true), .changed)
        transcript.receive(try page("""
        {"events":[{"kind":"assistant","sequence":4},{"kind":"user","sequence":5},
        {"kind":"suspended","sequence":6,"reason":"user_paused"}],"through":6,"more":false}
        """))
        XCTAssertEqual(SteeringCheckpoint.check(transcript, after: 3, paused: true), .changed)
    }

    func testReturnQueuesUntilPausedAndNeverSendsDuringPauseTransition() {
        typealias Delivery = DesktopModel.Delivery
        XCTAssertEqual(Delivery.onReturn(generating: false, paused: false, pausing: false), .message)
        XCTAssertEqual(Delivery.onReturn(generating: true, paused: false, pausing: false), .later)
        XCTAssertNil(Delivery.onReturn(generating: true, paused: false, pausing: true))
        XCTAssertNil(Delivery.onReturn(generating: false, paused: true, pausing: true))
        XCTAssertEqual(Delivery.onReturn(generating: false, paused: true, pausing: false), .steer)
    }

    func testRetainedHistoryBoundsRequestsAndRepliesIndependently() throws {
        func rows(_ sizes: [Int]) throws -> [ConversationRow] {
            let events = sizes.enumerated().map { index, size in
                ["sequence": index + 1, "kind": index.isMultiple(of: 2) ? "user" : "assistant",
                 "text": String(repeating: "a", count: size)] as [String: Any]
            }
            let data = try JSONSerialization.data(withJSONObject: events)
            return ConversationRow.group(try JSONDecoder().decode([Event].self, from: data))
        }

        // A 48-turn transcript of moderate requests and answers exceeded
        // the old combined byte limit and changed height on first scroll.
        let history = try rows(Array(repeating: 1_300, count: 96))
        XCTAssertEqual(TranscriptPosition.recentStart(in: history, limit: 96), 0)
        XCTAssertEqual(TranscriptPosition.recentStart(in: history, limit: 32), 64)
        XCTAssertEqual(TranscriptPosition.recentStart(in: try rows([1, 65_536]), limit: 96), 0)
        XCTAssertEqual(TranscriptPosition.recentStart(in: try rows([1, 1, 65_536]), limit: 96), 1)
        XCTAssertEqual(TranscriptPosition.recentStart(in: try rows([1, 65_537, 1]), limit: 96), 2)
    }

    func testOlderTextPairsStayLazyButInteractiveRepliesKeepTheirState() throws {
        func history(_ rich: String? = nil, count: Int = 128) throws -> [ConversationRow] {
            let events = (0..<count).map { index in
                ["sequence": index + 1, "kind": index.isMultiple(of: 2) ? "user" : "assistant",
                 "text": index == 65 ? (rich ?? "Answer") : "A short message"] as [String: Any]
            }
            let data = try JSONSerialization.data(withJSONObject: events)
            return ConversationRow.group(try JSONDecoder().decode([Event].self, from: data))
        }
        XCTAssertEqual(TranscriptPosition.renderStart(in: try history(count: 4)), 0)
        XCTAssertEqual(TranscriptPosition.renderStart(in: try history(count: 127)), 118)
        XCTAssertEqual(TranscriptPosition.renderStart(in: try history()), 120)
        for text in ["| a | b |", "```mermaid", "![photo](picture.png)", "https://example.org"] {
            let rows = try history(text)
            let start = TranscriptPosition.renderStart(in: rows)
            XCTAssertEqual(start, 64)
        }
    }

    func testReverseScrollCancelsPendingJumpDuringLazyReflow() {
        let bottom = CGRect(x: 0, y: -64_141, width: 935, height: 64_778)
        let earlier = CGRect(x: 0, y: -63_072, width: 935, height: 64_791)
        XCTAssertTrue(TranscriptPosition.leftBottom(previous: bottom, frame: earlier))
        XCTAssertFalse(TranscriptPosition.leftBottom(previous: earlier, frame: bottom))
        XCTAssertFalse(TranscriptPosition.leftBottom(previous: bottom, frame: bottom.insetBy(dx: 0, dy: 80)))
        XCTAssertFalse(TranscriptPosition.leftBottom(previous: nil, frame: earlier))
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
        for offset in [16, 28] {
            let rule = UnifiedDiff("@@ -0,0 +1,3 @@\n+button {\n+  translate: 0 -\(offset)px;\n+}")
            XCTAssertEqual(ReviewModel.sample(rule), "+ button { translate: 0 -\(offset)px; }")
        }
        let second = UnifiedDiff("@@ -1 +1 @@\n-Old\n+Lake Light")
        XCTAssertEqual(ReviewModel.sample(second), "+ Lake Light")
        XCTAssertEqual(ReviewModel.sample(UnifiedDiff("@@ -1 +0,0 @@\n-Old")), "− Old")
        XCTAssertNil(ReviewModel.sample(UnifiedDiff("--- a\n+++ b")))
    }

    func testTurnActivityUsesTheExactPendingDispatchAcrossPolls() throws {
        var transcript = Transcript()
        let dispatched = try page("""
        {"events":[],"through":1,"more":false,"activity":{"tool_calls":[
          {"id":"a","name":"workspace.read","label":"Read first.txt"},
          {"id":"b","name":"workspace.read","label":"Read second.txt"}]}}
        """)
        transcript.receive(dispatched)
        let active = try page("""
        {"events":[],"through":1,"more":false,"draft":"stale","activity":{
          "work_started_at_ms":12500,"work":{"step":"tool","name":"workspace.read","id":"b"}}}
        """)
        let current = try XCTUnwrap(RequestProgress(page: active, transcript: transcript))
        XCTAssertEqual(current.title, "Reading a file")
        XCTAssertEqual(current.target, "Read second.txt")
        XCTAssertEqual(current.started, Date(timeIntervalSince1970: 12.5))
        XCTAssertFalse(active.generatingReply)
        let other = try page("""
        {"events":[],"through":1,"more":false,"activity":{"work":{"step":"tool","name":"workspace.search","id":"b"}}}
        """)
        XCTAssertNil(RequestProgress(page: other, transcript: transcript)?.target)
        transcript.receive(try page("""
        {"events":[{"kind":"tool","sequence":2,"name":"workspace.read"}],"through":2,"more":false,
         "activity":{"records":[{"sequence":2,"kind":"tool","name":"workspace.read","call_id":"b","outcome":"succeeded"}]}}
        """))
        XCTAssertNil(RequestProgress(page: active, transcript: transcript)?.target)
        XCTAssertEqual(transcript.rows.first?.first.toolLabel, "Read second.txt")
    }

    func testActivityNeverInventsAStartAndStopsForRecovery() throws {
        var transcript = Transcript()
        let waiting = try page("""
        {"events":[],"through":0,"more":false,"activity":{"work":{"step":"waiting_for_model"}}}
        """)
        let step = try XCTUnwrap(RequestProgress(page: waiting, transcript: transcript))
        XCTAssertNil(step.started)
        XCTAssertEqual(step.label(provider: "ChatGPT"), "Waiting for ChatGPT")
        let verifying = try page("""
        {"events":[],"through":0,"more":false,"activity":{"task_stage":"verifying","work":{"step":"preparing"}}}
        """)
        XCTAssertEqual(verifying.progress, "Verifying results")
        let failed = try page("""
        {"events":[{"sequence":1,"kind":"suspended","reason":"provider_unavailable"}],
         "through":1,"more":false,"conversation":{"waiting":1}}
        """)
        transcript.receive(failed)
        XCTAssertNil(RequestProgress(page: failed, transcript: transcript))
        let paused = try page("""
        {"events":[],"through":1,"more":false,"paused":true,"activity":{"work":{"step":"writing_reply"}}}
        """)
        XCTAssertNil(RequestProgress(page: paused, transcript: transcript))
    }

    @MainActor
    func testSuccessfulToolUsesTheCurrentEditDecisionAndDoesNotClaimApplication() throws {
        var transcript = Transcript()
        transcript.receive(try page("""
        {"through":2,"more":false,"events":[{"sequence":2,"kind":"tool","name":"workspace.edit",
        "outcome":"succeeded"}],"activity":{
        "tool_calls":[{"id":"a","name":"workspace.edit","label":"Propose edit to site.css"}],
        "records":[{"sequence":2,"kind":"tool","name":"workspace.edit","call_id":"a","edit_id":7,"summary":"Needs approval"}]}}
        """))
        let events = transcript.messages
        XCTAssertNil(events.first?.editDiffId)
        XCTAssertEqual(events.first?.activityEditId, 7)
        XCTAssertEqual(ActivityRow.summary(events, edits: []), "Change #7")
        for state in [EditState.pending, .applying, .applied, .rejected, .stale, .interrupted] {
            let edit = EditSummary(id: 7, path: "site.css", digest: "saved", state: state, detail: nil)
            XCTAssertEqual(ActivityRow.summary(events, edits: [edit]), "Change #7 · \(state.label)")
        }
    }

    @MainActor
    func testMultipleChangesNeverUseTheLastDecisionForTheWholeGroup() throws {
        let events = try page("""
        {"through":2,"more":false,"events":[
          {"sequence":1,"kind":"tool","name":"workspace.edit","outcome":"succeeded","edit_diff_id":7},
          {"sequence":2,"kind":"tool","name":"workspace.edit","outcome":"succeeded","edit_diff_id":8}]}
        """).events
        let rejected = EditSummary(id: 8, path: "b.txt", digest: "b", state: .rejected, detail: nil)
        let pending = EditSummary(id: 7, path: "a.txt", digest: "a", state: .pending, detail: nil)
        let applied = EditSummary(id: 7, path: "a.txt", digest: "a", state: .applied, detail: nil)
        XCTAssertEqual(ActivityRow.summary(events, edits: [pending, rejected]), "2 actions · 1 awaiting approval")
        XCTAssertEqual(ActivityRow.summary(events, edits: [applied, rejected]), "2 actions · 2 changes")
    }

    @MainActor
    func testMixedResearchGroupsKeepOutcomesVisible() throws {
        let web = try page("""
        {"through":3,"more":false,"events":[
          {"sequence":1,"kind":"tool","name":"web.search","outcome":"succeeded"},
          {"sequence":2,"kind":"tool","name":"web.fetch","outcome":"succeeded"},
          {"sequence":3,"kind":"tool","name":"web.fetch","outcome":"unknown"}]}
        """)
        XCTAssertEqual(ActivityRow.summary(Array(web.events.prefix(2))), "1 web search · 1 page read")
        XCTAssertEqual(ActivityRow.summary(web.events), "3 actions · 1 unconfirmed")
    }

    func testLiveProgressDoesNotRequireReplyTextAndPauseOverridesStaleWork() throws {
        let waiting = try page("""
        {"events":[],"through":1,"more":false,"activity":{"work":{"step":"waiting_for_model"}}}
        """)
        XCTAssertEqual(waiting.progress, "Waiting for a response")
        XCTAssertTrue(waiting.generatingReply)
        XCTAssertEqual(waiting.nextPoll(afterAdmission: .seconds(3)), .milliseconds(125))
        let working = try page("""
        {"events":[],"through":1,"more":false,"activity":{"work":{"step":"tool","name":"workspace.search"}}}
        """)
        XCTAssertEqual(working.progress, "Searching the project")
        XCTAssertFalse(working.generatingReply)
        XCTAssertEqual(working.nextPoll(afterAdmission: .seconds(3)), .milliseconds(500))
        XCTAssertTrue(try page(#"{"through":2,"more":false,"events":[],"draft":"partial"}"#).generatingReply)
        let paused = try page("""
        {"events":[],"through":1,"more":false,"paused":true,"draft":"partial","conversation":{"waiting":1}}
        """)
        XCTAssertNil(paused.progress)
        XCTAssertFalse(paused.generatingReply)
        XCTAssertEqual(paused.nextPoll(afterAdmission: .seconds(3)), .milliseconds(500))
        let idle = try page("""
        {"events":[],"through":1,"more":false,"activity":{"records":[]},"conversation":{"waiting":0}}
        """)
        XCTAssertNil(idle.progress)
        XCTAssertEqual(idle.nextPoll(afterAdmission: .seconds(3)), .milliseconds(500))
        XCTAssertEqual(idle.nextPoll(afterAdmission: .zero), .milliseconds(90))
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
    func testCodeModeShowsReadsWithoutCountingTheProgramAsAnotherFile() throws {
        var transcript = Transcript()
        transcript.receive(try page("""
        {"through":3,"more":false,"events":[
          {"sequence":1,"kind":"tool","name":"workspace.read","outcome":"succeeded"},
          {"sequence":2,"kind":"tool","name":"workspace.read","outcome":"succeeded"},
          {"sequence":3,"kind":"tool","name":"tools.execute","outcome":"succeeded"}],
         "activity":{"tool_calls":[
          {"id":"a","name":"workspace.read","label":"Read entry"},
          {"id":"b","name":"workspace.read","label":"Read alpha"},
          {"id":"c","name":"tools.execute","label":"Run Lua program"}],
          "records":[
          {"sequence":1,"kind":"tool","call_id":"a","name":"workspace.read"},
          {"sequence":2,"kind":"tool","call_id":"b","name":"workspace.read"},
          {"sequence":3,"kind":"tool","call_id":"c","name":"tools.execute","summary":"2 reads"}]}}
        """))
        let events = try XCTUnwrap(transcript.rows.first?.operations)
        XCTAssertEqual(ActivityRow.summary(events), "Analyzed 2 files")
        XCTAssertEqual(events.last?.operationTitle, "Code Mode")
        XCTAssertEqual(ActivityRow.summary(Array(events.suffix(1))), "Code Mode · 2 reads")
        let rejected = try page("""
        {"through":1,"more":false,"events":[
          {"sequence":1,"kind":"tool","name":"tools.execute","outcome":"failed"}]}
        """)
        XCTAssertEqual(ActivityRow.summary(rejected.events), "Code Mode failed")
    }

    @MainActor
    func testVerifiedReuseIsDistinctFromReadingTheFileAgain() throws {
        var transcript = Transcript()
        transcript.receive(try page("""
        {"through":2,"more":false,"events":[
          {"sequence":1,"kind":"tool","name":"workspace.read","outcome":"succeeded"},
          {"sequence":2,"kind":"tool","name":"tools.execute","outcome":"succeeded"}],
         "activity":{"tool_calls":[
          {"id":"a","name":"workspace.read","label":"Check stock.csv"},
          {"id":"b","name":"tools.execute","label":"Run Lua program"}],
          "records":[
          {"sequence":1,"kind":"tool","call_id":"a","name":"workspace.read","summary":"Checked file version"},
          {"sequence":2,"kind":"tool","call_id":"b","name":"tools.execute","summary":"Reused verified result"}]}}
        """))
        let events = try XCTUnwrap(transcript.rows.first?.operations)
        XCTAssertEqual(ActivityRow.summary(events), "Reused verified result")

        let updated = try page("""
        {"through":2,"more":false,"events":[
          {"sequence":1,"kind":"tool","name":"workspace.read","outcome":"succeeded"},
          {"sequence":2,"kind":"tool","name":"tools.execute","outcome":"succeeded"}]}
        """)
        let rechecked = [try XCTUnwrap(events.first)] + updated.events
        XCTAssertEqual(ActivityRow.summary(rechecked), "1 version check · 1 file read")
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
