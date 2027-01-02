import XCTest
@testable import RexyClient

final class ConversationTests: XCTestCase {
    func testReviewCardsFollowRepliesWithoutCrossingRequestBoundaries() throws {
        let events = try JSONDecoder().decode([Event].self, from: Data("""
        [{"sequence":1,"kind":"user"},{"sequence":2,"kind":"tool"},
         {"sequence":3,"kind":"tool"},{"sequence":4,"kind":"assistant"},
         {"sequence":5,"kind":"user"},{"sequence":6,"kind":"suspended"},
         {"sequence":7,"kind":"assistant"},{"sequence":8,"kind":"user"},
         {"sequence":9,"kind":"assistant"},{"sequence":10,"kind":"user"}]
        """.utf8))
        let rows = ConversationRow.group(events)
        let requests = rows.indices.map { ConversationRow.reviewRequest(at: $0, in: rows)?.sequence }
        XCTAssertEqual(requests, [nil, nil, 1, 5, nil, nil, nil, 8, 10])
    }

    func testProviderRetryFollowsTheLatestRunAcrossHistoryPages() throws {
        var transcript = Transcript()
        func receive(_ through: Int, _ events: String, more: Bool = false) throws {
            let page = try JSONDecoder().decode(EventPage.self, from: Data("""
            {"through":\(through),"more":\(more),"events":[\(events)]}
            """.utf8))
            transcript.receive(page)
        }

        try receive(1, #"{"sequence":1,"kind":"suspended","reason":"provider_unauthorized"}"#, more: true)
        XCTAssertNil(transcript.providerFailure)
        try receive(2, #"{"sequence":2,"kind":"ended"}"#)
        XCTAssertEqual(transcript.providerFailure?.sequence, 1)
        XCTAssertTrue(transcript.providerFailure?.needsProviderSignIn == true)
        try receive(3, #"{"sequence":3,"kind":"started"}"#)
        XCTAssertNil(transcript.providerFailure)
        try receive(4, #"{"sequence":4,"kind":"suspended","reason":"chatgpt_account_needs_attention"}"#)
        transcript.didRetry(1)
        XCTAssertEqual(transcript.providerFailure?.sequence, 4)
        transcript.didRetry(4)
        XCTAssertNil(transcript.providerFailure)
        try receive(5, #"{"sequence":5,"kind":"suspended","reason":"provider_retry_scheduled"}"#)
        XCTAssertNil(transcript.providerFailure)
        try receive(6, #"{"sequence":6,"kind":"suspended","reason":"user_paused"}"#)
        XCTAssertNil(transcript.providerFailure)
        try receive(7, #"{"sequence":7,"kind":"suspended","reason":"provider_unavailable"}"#)
        XCTAssertEqual(transcript.providerFailure?.needsProviderSignIn, false)
        try receive(8, #"{"sequence":8,"kind":"assistant","text":"Recovered"}"#)
        XCTAssertNil(transcript.providerFailure)
    }

    func testActivityDoesNotMergeAcrossAnswers() throws {
        let events = try JSONDecoder().decode([Event].self, from: Data("""
        [{"sequence":1,"kind":"tool"},{"sequence":2,"kind":"tool"},
         {"sequence":3,"kind":"assistant"},{"sequence":4,"kind":"tool"}]
        """.utf8))
        let rows = ConversationRow.group(events)
        XCTAssertEqual(rows.map(\.id), [1,3,4])
        XCTAssertEqual(rows.map { $0.operations.count }, [2,0,1])
    }

    func testReferencesStayInsideProject() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        try Data().write(to: root.appendingPathComponent("hero.tsx"))
        try FileManager.default.createSymbolicLink(atPath: root.appendingPathComponent("exit").path,
                                                   withDestinationPath: "/etc")
        XCTAssertNotNil(WorkspaceReference.file("hero.tsx", root: root))
        XCTAssertNil(WorkspaceReference.file("exit/hosts", root: root))
        XCTAssertNil(WorkspaceReference.file("../hero.tsx", root: root))
        XCTAssertNil(WorkspaceReference.link("https://key@host.com"))
        XCTAssertNil(WorkspaceReference.link("javascript:alert(1)"))
        XCTAssertEqual(WorkspaceReference.link("localhost:3000")?.scheme, "http")
        XCTAssertEqual(WorkspaceReference.link("src/Hero.tsx")?.scheme, "rexy-file")
        XCTAssertEqual(WorkspaceReference.link("src/Hero.tsx:5")?.path, "/src/Hero.tsx")
        XCTAssertEqual(WorkspaceReference.link("src/Hero.tsx:5")?.fragment, "5")
        XCTAssertNil(WorkspaceReference.link("src/Hero.tsx:0"))
        XCTAssertNil(WorkspaceReference.link("../Hero.tsx:5"))
        XCTAssertNil(WorkspaceReference.link("https://user:password@example.org"))
    }
}

extension ConversationTests {
    func testImageOrderAndLimits() throws {
        let image = Annotation(tabID: UUID(), image: "private", label: "personal")
        let text = Annotation.message("Review", with: [image, image])
        XCTAssertEqual(text, "Review\n\n[Image #1]\n\n[Image #2]")
        XCTAssertThrowsError(try Prompt(text, images: Array(repeating: "test", count: 9)))
        XCTAssertThrowsError(try Prompt(text, images: [String(repeating: "a", count: 3_932_161)]))
    }
}

extension ConversationTests {
    func testActiveRequestIsNoLongerQueued() throws {
        let page = try JSONDecoder().decode(EventPage.self, from: Data("""
        {"conversation":{"waiting":0},"activity":{"work":{"step":"waiting_for_model"}},"events":[],"more":false,"through":1}
        """.utf8))
        XCTAssertNotNil(page.activity?.work)
    }
}

extension ConversationTests {
    func testDefaultChatMustBeVisibleAndPresentInTheLiveCatalog() throws {
        let sessions = try JSONDecoder().decode([Session].self, from: Data("""
        [{"session":"newest"},{"session":"middle"},{"session":"oldest"}]
        """.utf8))
        var history = ProjectHistory()
        history.record(sessions, active: "oldest", provider: "offline")
        XCTAssertEqual(history.preferredSession(in: sessions, connection: "offline"), "oldest")
        XCTAssertEqual(history.preferredSession(in: sessions, connection: "configured"), "newest")
        history.connection = "openai-team"
        XCTAssertEqual(history.preferredSession(in: sessions, connection: "openai-team"), "oldest")
        XCTAssertEqual(history.preferredSession(in: sessions, connection: "openai-other"), "newest")
        history.archived.insert("newest")
        history.hidden.insert("oldest")
        XCTAssertEqual(history.preferredSession(in: sessions, connection: "openai-team"), "middle")
        history.hidden.removeAll()
        XCTAssertEqual(history.preferredSession(in: Array(sessions.prefix(2)), connection: "openai-team"), "middle")
        history.archived.insert("middle")
        history.hidden.insert("oldest")
        XCTAssertNil(history.preferredSession(in: sessions, connection: "openai-team"))
        XCTAssertNil(history.preferredSession(in: [], connection: "openai-team"))
    }

    func testPreviewHidesToolEventsAndSkipsTheConversationTitle() throws {
        let events = try JSONDecoder().decode([Event].self, from: Data("""
        [{"sequence":1,"kind":"user","text":"Plan"},
         {"sequence":2,"kind":"assistant","text":"Review\\n  the budget."},
         {"sequence":3,"kind":"tool","text":"private"}]
        """.utf8))
        XCTAssertEqual(ConversationMatch.preview(in: events, offline: false, title: "Plan"), "Review the budget.")
        XCTAssertNil(ConversationMatch.preview(in: [events[0], events[2]], offline: false, title: "Plan"))
    }

    func testMessageSearchMatchesLatestVisibleTextAndIgnoresToolOutput() throws {
        let events = try JSONDecoder().decode([Event].self, from: Data("""
        [{"sequence":1,"kind":"user","text":"What is the translation?"},
         {"sequence":2,"kind":"assistant","text":"Current translation is 2px."},
         {"sequence":3,"kind":"tool","text":"private translation"}]
        """.utf8))
        let hit = try XCTUnwrap(ConversationMatch.find(in: events, term: "TRANSLATION", offline: false))
        XCTAssertEqual(hit.sequence, 2)
        XCTAssertEqual(hit.excerpt, "Current translation is 2px.")
        XCTAssertNil(ConversationMatch.find(in: events, term: "private", offline: false))
        XCTAssertNil(ConversationMatch.find(in: events, term: "", offline: false))
        let long = String(repeating: "abc ", count: 100)
        let snippet = try XCTUnwrap(ConversationMatch(text: long + "résumé" + long, term: "resume"))
        XCTAssertTrue(snippet.excerpt.contains("résumé"))
        XCTAssertLessThanOrEqual(snippet.excerpt.count, 76)
    }

    #if os(macOS)
    func testExcerptUsesRenderedReplyBeforeClipping() throws {
        let events = try JSONDecoder().decode([Event].self, from: Data("""
        [{"sequence":9,"kind":"assistant","text":"**484 CSS px** (472 + 12) **Image supplied:** No."}]
        """.utf8))
        let hit = try XCTUnwrap(ConversationMatch.find(in: events, term: "Image supplied", offline: false))
        XCTAssertFalse(hit.excerpt.contains("**"))
        XCTAssertTrue(hit.excerpt.contains("Image supplied: No."))
    }
    #endif

    func testPersistentVisibleProjectHistory() throws {
        let sessions = try JSONDecoder().decode([Session].self, from: Data("""
        [{"session":"a","preview":"first line\\nprivate","activityMs":1000},{"session":"b","title":"Next"}]
        """.utf8))
        var history = ProjectHistory()
        history.record(sessions, active: "a", provider: "offline")
        history.pinned.insert("b")
        XCTAssertEqual(history.visible(search: "", archive: false).map(\.id), ["b","a"])
        history.archived.insert("b")
        XCTAssertTrue(history.visible(search: "message", archive: false, matching: ["b"]).isEmpty)
        XCTAssertEqual(history.visible(search: "message", archive: true, matching: ["b"]).map(\.id), ["b"])
        history.hidden.insert("b")
        XCTAssertTrue(history.visible(search: "message", archive: true, matching: ["b"]).isEmpty)
        XCTAssertEqual(history.visible(search: "fir", archive: false).first?.name, "first line")
        XCTAssertEqual(history.rows.first?.age(at: Date(timeIntervalSince1970: 3601)), "1h")
        XCTAssertEqual(try JSONDecoder().decode(ProjectHistory.self, from: JSONEncoder().encode(history)), history)
    }
}

extension ConversationTests {
    func testActionsAreBoundedAndSourceMatchesIncludeLineNumbers() async throws {
        for command in ["rm file", "file ../secret", "web file:///etc/passwd", "select body:has(input)",
                        "select h1\nreview", "move 0 3000", "approve", "execute"] {
            XCTAssertNil(DesktopAction(command))
        }
        XCTAssertEqual(DesktopAction("move -12 7"), .move(-12, 7))
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        try Data("export default\n<h1>Into the wild.</h1>".utf8).write(to: root.appendingPathComponent("Hero.tsx"))
        let matches = await DesktopAction.sources(containing: "Into the wild.", in: root)
        XCTAssertEqual(matches.first?.id, "Hero.tsx")
        XCTAssertEqual(matches.first?.line, 2)
        let alias = root.deletingLastPathComponent().appendingPathComponent(UUID().uuidString)
        try FileManager.default.createSymbolicLink(at: alias, withDestinationURL: root)
        defer { try? FileManager.default.removeItem(at: alias) }
        let aliased = await DesktopAction.sources(containing: "Into the wild.", in: alias)
        XCTAssertEqual(aliased.first?.id, "Hero.tsx")
    }
}

extension ConversationTests {
    func testIncrementalRowsSurviveReplayAndPageBoundaries() throws {
        var transcript = Transcript()
        for i in 1...500 {
            let page = try JSONDecoder().decode(EventPage.self, from: Data("""
            {"through":\(i),"more":true,"events":[{"sequence":\(i),"kind":"tool"}]}
            """.utf8))
            transcript.receive(page)
            transcript.receive(page)
        }
        XCTAssertEqual(transcript.rows.count, 1)
        XCTAssertEqual(transcript.rows.first?.operations.map(\.sequence), transcript.messages.map(\.sequence))
        XCTAssertEqual(transcript.rows.first?.operations.count, 500)
    }
}

extension ConversationTests {
    private func page(_ json: String) throws -> EventPage {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(EventPage.self, from: Data(json.utf8))
    }

    func testResumedReplyKeepsItsRequestAndActivity() throws {
        var transcript = Transcript()
        transcript.receive(try page("""
        {"through":4,"more":false,"paused":true,"events":[
          {"sequence":1,"kind":"user","text":"Which rule wins?"},
          {"sequence":2,"kind":"tool","name":"workspace.read","outcome":"succeeded"},
          {"sequence":3,"kind":"suspended","reason":"user_paused"},
          {"sequence":4,"kind":"ended"}]}
        """))
        transcript.receive(try page("""
        {"through":8,"more":false,"events":[
          {"sequence":5,"kind":"started"},
          {"sequence":6,"kind":"tool","name":"workspace.search","outcome":"succeeded"},
          {"sequence":7,"kind":"assistant","text":"The last rule."},
          {"sequence":8,"kind":"ended"}]}
        """))
        XCTAssertEqual(transcript.messages.map(\.sequence), [1, 2, 3, 6, 7])
        XCTAssertEqual(transcript.rows.map(\.id), [1, 2, 7])
        XCTAssertEqual(transcript.rows[1].operations.map(\.sequence), [2, 6])
        XCTAssertEqual(ConversationRow.reviewRequest(at: transcript.rows.count - 1, in: transcript.rows)?.sequence, 1)
    }
}
