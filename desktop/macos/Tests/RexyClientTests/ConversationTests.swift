import XCTest
@testable import RexyClient

final class ConversationTests: XCTestCase {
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
    func testPersistentVisibleProjectHistory() throws {
        let sessions = try JSONDecoder().decode([Session].self, from: Data("""
        [{"session":"a","preview":"first line\\nprivate","activityMs":1000},{"session":"b","title":"Next"}]
        """.utf8))
        var history = ProjectHistory()
        history.record(sessions, active: "a", provider: "offline")
        history.pinned.insert("b")
        XCTAssertEqual(history.visible(search: "", archive: false).map(\.id), ["b","a"])
        history.archived.insert("b")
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
