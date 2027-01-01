import Combine
import RexyClient
import XCTest
@testable import RexyDesktop

final class ConversationSearchTests: XCTestCase {
    func testMovedSearchPreservesConnectionAndLatestLinePosition() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let sessions = root.appendingPathComponent("Sessions", isDirectory: true)
        let chat = SidebarChat(url: root, id: UUID().uuidString, connection: "offline")
        let file = try EarlierChat.archiveURL(chat.id, connection: chat.connection, sessions: sessions)
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        let entry = EarlierChat(id: "old", path: root.path, name: "Old project", title: "Survey", pending: 0,
                                lines: [.init(user: true, text: "Orchid"), .init(user: false, text: "New orchid")])
        try JSONEncoder().encode([entry]).write(to: file)
        let result = try await chat.matchEarlier(term: "orchid", sessions: sessions)
        XCTAssertEqual(result?.sequence, -2)
        XCTAssertEqual(result?.excerpt, "New orchid")
        let other = SidebarChat(url: root, id: chat.id, connection: "other")
        let missing = try await other.matchEarlier(term: "orchid", sessions: sessions)
        XCTAssertNil(missing)
        XCTAssertThrowsError(try EarlierChat.read(chat.id, connection: "../offline", sessions: sessions))
        try Data("broken".utf8).write(to: file)
        do {
            _ = try await chat.matchEarlier(term: "orchid", sessions: sessions)
            XCTFail("An unreadable move archive must surface as incomplete search.")
        } catch is DecodingError {}
    }

    @MainActor
    func testOpeningAndClosingSearchDoesNotInvalidateUnrelatedViews() throws {
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(historyDefaults: defaults)
        defer { model.tabs.shutDown() }
        let observer = model.objectWillChange.sink {
            XCTFail("Search navigation should only invalidate views that read its presentation state")
        }
        defer { observer.cancel() }
        model.showSearch()
        XCTAssertTrue(model.showingSearch)
        model.conversationSearch.query = "sapphire"
        model.leaveSearch()
        XCTAssertFalse(model.showingSearch)
    }

    @MainActor
    func testSearchIsAWindowDestinationAndPickersRemainIndependent() throws {
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(historyDefaults: defaults)
        defer { model.tabs.shutDown() }
        let folder = URL(fileURLWithPath: "/tmp/Fieldwork")
        model.recent = [folder]
        model.layout = .workspace
        model.showSearch(project: URL(fileURLWithPath: folder.path, isDirectory: true))
        XCTAssertEqual(model.conversationSearch.filters.project, folder)
        XCTAssertTrue(model.showingSearch)
        XCTAssertTrue(model.showsSidebar)
        XCTAssertNil(model.searchMode)
        model.conversationSearch.followSidebar(archive: true)
        XCTAssertTrue(model.conversationSearch.filters.archive)
        model.conversationSearch.filters.archive = false
        model.conversationSearch.followSidebar(archive: true)
        XCTAssertFalse(model.conversationSearch.filters.archive)
        model.conversationSearch.query = "sapphire"
        model.runCommand(.palette)
        XCTAssertEqual(model.searchMode, .commands)
        model.searchMode = nil
        XCTAssertTrue(model.showingSearch)
        model.leaveSearch()
        XCTAssertFalse(model.showsSidebar)
        model.runCommand(.search)
        XCTAssertEqual(model.conversationSearch.filters.project, folder)
        XCTAssertEqual(model.conversationSearch.query, "sapphire")
        model.runCommand(.library)
        XCTAssertTrue(model.showingLibrary)
        XCTAssertFalse(model.showingSearch)
        model.recent = []
        model.runCommand(.search)
        XCTAssertNil(model.conversationSearch.filters.project)
        model.leaveSearch()
        XCTAssertTrue(model.showingLibrary)
        model.libraryEditing = true
        model.runCommand(.search)
        XCTAssertFalse(model.showingSearch)
    }

    @MainActor
    func testFiltersNarrowLocalCandidatesBeforeMessageSearch() throws {
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(historyDefaults: defaults)
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(suite)
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let start = Calendar.current.startOfDay(for: now)
        let week = try XCTUnwrap(Calendar.current.date(byAdding: .day, value: -6, to: start))
        let month = try XCTUnwrap(Calendar.current.date(byAdding: .day, value: -29, to: start))
        let dates = [month.addingTimeInterval(-1), month, week, now, now, now, now]
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let sessions = try dates.enumerated().map { index, date in
            let data: [String: Any] = ["session": "\(index)", "title": "Résumé \(index)",
                                       "activity_ms": Int64(date.timeIntervalSince1970 * 1000)]
            return try decoder.decode(Session.self, from: JSONSerialization.data(withJSONObject: data))
        }
        var history = ProjectHistory()
        history.record(sessions, active: nil, provider: "offline")
        history.collapsed = true
        history.pinned = ["1", "3"]
        history.setUnread(true, for: "3", connection: history.connectionKey)
        history.setUnread(true, for: "1", connection: "other")
        history.hidden = ["4"]
        history.relocated = ["5"]
        history.archived = ["6"]
        model.projects[url.path] = history
        model.recent = [url]

        func ids(_ filters: ConversationFilters) -> [String] {
            ConversationSearchScope(model, query: "  resume ", filters: filters, now: now)
                .results().map { $0.id.id }
        }
        XCTAssertEqual(ids(.init()), ["3", "2", "1", "0"])
        let directory = URL(fileURLWithPath: url.path, isDirectory: true)
        XCTAssertEqual(ids(.init(project: directory)), ["3", "2", "1", "0"])
        XCTAssertEqual(ids(.init(activity: .today)), ["3"])
        XCTAssertEqual(ids(.init(activity: .week)), ["3", "2"])
        XCTAssertEqual(ids(.init(activity: .month)), ["3", "2", "1"])
        XCTAssertEqual(ids(.init(pinned: true)), ["3", "1"])
        XCTAssertEqual(ids(.init(activity: .week, pinned: true)), ["3"])
        XCTAssertEqual(ids(.init(archive: true)), ["6"])
        XCTAssertEqual(ids(.init(unread: true, pinned: true)), ["3"])
        let rows = ConversationSearchScope(model, query: "", filters: .init()).results()
        XCTAssertEqual(SearchLocation.Order.oldest.arrange(rows).map(\.id.id), ["0", "1", "2", "3"])
        XCTAssertEqual(SearchLocation.Order.title.arrange(rows).map(\.title), rows.map(\.title).sorted())
        let messages = ConversationSearchScope(model, query: "resume", filters: .init(field: .messages, pinned: true))
        XCTAssertEqual(messages.candidates.map { $0.id.id }, ["3", "1"])
        XCTAssertTrue(messages.results().isEmpty)
        let source = try XCTUnwrap(messages.candidates.first?.id)
        let hit = try XCTUnwrap(ConversationMatch(text: "Resume now", term: "resume", sequence: 17))
        let results = messages.results(messages: [source: hit])
        XCTAssertEqual(results.map(\.id), [source])
        XCTAssertEqual(results.first?.match?.sequence, 17)
        let other = SidebarChat(url: url.appendingPathComponent("Other"), id: source.id, connection: source.connection)
        model.projects[other.url.path] = history
        model.recent.append(other.url)
        XCTAssertNotEqual(source.reference, other.reference)
        let lookup = ConversationSearchScope(model, query: source.reference, filters: .init())
        XCTAssertEqual(lookup.results().map(\.id), [source])
        model.projects[url.path]?.connection = "other"
        XCTAssertTrue(ConversationSearchScope(model, query: source.reference, filters: .init()).results().isEmpty)
        model.showSearch()
        model.openSearchResult(try XCTUnwrap(results.first))
        XCTAssertTrue(model.showingSearch, "A removed or reconnected result must not navigate")
        XCTAssertNil(model.messageLocation)
    }
}
