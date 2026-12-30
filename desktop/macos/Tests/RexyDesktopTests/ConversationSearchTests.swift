import RexyClient
import XCTest
@testable import RexyDesktop

final class ConversationSearchTests: XCTestCase {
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
        XCTAssertEqual(ids(.init(activity: .today)), ["3"])
        XCTAssertEqual(ids(.init(activity: .week)), ["3", "2"])
        XCTAssertEqual(ids(.init(activity: .month)), ["3", "2", "1"])
        XCTAssertEqual(ids(.init(pinned: true)), ["3", "1"])
        XCTAssertEqual(ids(.init(activity: .week, pinned: true)), ["3"])
        XCTAssertEqual(ids(.init(archive: true)), ["6"])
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
        model.openSearchResult(try XCTUnwrap(results.first))
        XCTAssertNil(model.messageLocation)
    }
}
