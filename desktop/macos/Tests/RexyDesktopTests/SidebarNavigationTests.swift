import RexyClient
import XCTest
@testable import RexyDesktop

final class SidebarNavigationTests: XCTestCase {
    private func history() throws -> ProjectHistory {
        let data = (1...100).map {
            ["session": String($0), "title": "Session \($0)", "activityMs": 101 - $0] as [String: Any]
        }
        let sessions = try JSONDecoder().decode([Session].self, from: JSONSerialization.data(withJSONObject: data))
        var history = ProjectHistory()
        history.record(sessions, active: nil, provider: "offline")
        return history
    }

    func testRangeIncludesOnlyDisplayedRowsUntilExplicitExpansion() throws {
        var item = try history()
        item.pinned = ["99"]
        item.archived = ["2"]
        item.relocated = ["3"]
        item.hidden = ["4"]
        let rows = item.visible(search: "", archive: false)
        func chat(_ id: String) -> SidebarChat {
            SidebarChat(url: URL(fileURLWithPath: "/A"), id: id, connection: item.connectionKey)
        }
        var selection = SidebarSelection()
        let preview = SidebarRows.visible(rows, active: "85", all: false, selected: []).map(\.id)
        XCTAssertEqual(preview, ["99", "1", "5", "6", "85"])
        selection.extend(to: chat("99"), active: chat("85"), order: preview, toggle: false)
        XCTAssertEqual(selection.ids, Set(preview))
        let all = SidebarRows.visible(rows, active: "85", all: true, selected: selection.ids).map(\.id)
        XCTAssertEqual(all.count, 97)
        selection.extend(to: chat("56"), active: chat("85"), order: all, toggle: false)
        XCTAssertEqual(selection.ids, Set((56...85).map(String.init)))
    }

    func testBadgeAndMarkedRowsRespectHistoryScope() throws {
        var item = try history()
        item.hidden = ["1"]
        item.relocated = ["2"]
        item.archived = ["3"]
        for id in ["1", "2", "3", "50", "51"] {
            item.setUnread(true, for: id, connection: item.connectionKey)
        }
        item.setUnread(true, for: "6", connection: "other")
        XCTAssertEqual(item.unreadCount(archive: true), 1)
        XCTAssertEqual(item.unreadCount(archive: false), 2)
        let rows = item.visible(search: "", archive: false)
        let shown = SidebarRows.visible(rows, active: "2", all: false, selected: ["1", "3", "70", "71"])
        XCTAssertEqual(shown.map(\.id), ["4", "5", "6", "70", "71"])
    }

    @MainActor
    func testFinderKeepsPinOrderAndOmitsChatsAndMoveOrigin() throws {
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(historyDefaults: defaults)
        let chats = try XCTUnwrap(model.chatsURL)
        let folders = (1...30).map { URL(fileURLWithPath: "/Team \($0)/Reports", isDirectory: true) }
        let pinned = folders[21]
        model.projects[pinned.path] = ProjectHistory()
        model.projects[pinned.path]?.projectName = "Résumé"
        model.projects[pinned.path]?.favorite = true
        model.recent = folders + [chats]
        XCTAssertEqual(model.projectMatches("", excluding: nil).first, pinned)
        XCTAssertEqual(model.projectMatches(" resume ", excluding: nil), [pinned])
        XCTAssertEqual(model.projectMatches("team 22/", excluding: nil), [pinned])
        XCTAssertEqual(model.projectMatches("", excluding: pinned), folders.filter { $0 != pinned })
        model.runCommand(.findProject)
        XCTAssertEqual(model.searchMode, .projects(nil))
    }

    func testDuplicateSearchTitlesAreLocalToTheirFolder() {
        func result(_ id: String, _ path: String) -> ConversationResult {
            let chat = SidebarChat(url: URL(fileURLWithPath: path), id: id, connection: "offline")
            return ConversationResult(id: chat, title: "Rollout", activity: nil, pinned: false, hasDraft: false)
        }
        let a = result("1", "/a"), b = result("2", "/a"), other = result("1", "/b")
        XCTAssertEqual(ConversationResult.duplicateTitles(in: [a, b, other]), [a.id, b.id])
    }
}
