import XCTest
@testable import RexyClient
@testable import RexyDesktop

final class SidebarSelectionTests: XCTestCase {
    let order = ["a", "b", "c", "d", "e"]

    private func chat(_ id: String, _ path: String = "/A") -> SidebarChat {
        SidebarChat(url: URL(fileURLWithPath: path), id: id, connection: "offline")
    }

    func testRangeReversesFromOriginalRowAndResetsBetweenGroups() {
        var selection = SidebarSelection()
        selection.extend(to: chat("a"), active: chat("c"), order: order, toggle: false)
        XCTAssertEqual(selection.ids, ["a", "b", "c"])
        selection.extend(to: chat("e"), active: chat("c"), order: order, toggle: false)
        XCTAssertEqual(selection.ids, ["c", "d", "e"])
        selection.extend(to: chat("d"), active: chat("c"), order: order, toggle: true)
        XCTAssertEqual(selection.ids, ["c", "e"])
        selection.extend(to: chat("a", "/B"), active: chat("c"), order: order, toggle: false)
        XCTAssertEqual(selection.ids, ["a"])
    }

    func testFreshChatBelowPinsAndUnreadSurvivesRestore() throws {
        let sessions = try JSONDecoder().decode([Session].self, from: Data("""
        [{"session":"a","activityMs":2000},{"session":"b","activityMs":1000},{"session":"new"},{"session":"p"},{"session":"old"}]
        """.utf8))
        var history = ProjectHistory()
        history.record(sessions, active: "new", provider: "offline")
        history.pinned.insert("p")
        let expected = ["p", "new", "a", "b", "old"]
        XCTAssertEqual(history.visible(search: "", archive: false).map(\.id), expected)
        history.record(sessions, active: "old", provider: "offline")
        XCTAssertEqual(history.visible(search: "", archive: false).map(\.id), expected)
        XCTAssertFalse(history.isUnread("new", connection: "offline"))
        history.setUnread(true, for: "a", connection: "offline")
        let restored = try JSONDecoder().decode(ProjectHistory.self, from: JSONEncoder().encode(history))
        XCTAssertTrue(restored.isUnread("a", connection: "offline"))
        XCTAssertFalse(restored.isUnread("a", connection: "other"))
        history.forget("a", connection: "offline")
        XCTAssertFalse(history.isUnread("a", connection: "offline"))
    }

    @MainActor
    func testOnlyUnseenAssistantTextMarksUnread() throws {
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(historyDefaults: defaults)
        let other = chat("b")
        model.projects[other.url.path] = ProjectHistory()
        let events = try JSONDecoder().decode([Event].self, from: Data("""
        [{"sequence":1,"kind":"user","text":"Hi"},{"sequence":2,"kind":"ended"},{"sequence":3,"kind":"assistant","text":"Hello"}]
        """.utf8))
        model.receiveReplies(Array(events.prefix(2)), in: other)
        XCTAssertEqual(model.projects[other.url.path]?.isUnread("b", connection: "offline"), false)
        model.receiveReplies(events, in: other)
        XCTAssertEqual(model.projects[other.url.path]?.isUnread("b", connection: "offline"), true)
        model.readReplies(in: other)
        model.receiveReplies(events, in: other)
        XCTAssertEqual(model.projects[other.url.path]?.isUnread("b", connection: "offline"), false)
    }
}
