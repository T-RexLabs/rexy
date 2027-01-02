import XCTest
import RexyClient
@testable import RexyDesktop

final class ChangeHistoryTests: XCTestCase {
    private func edit(_ id: Int, _ state: String = "pending", path: String = "hero.html") throws -> EditSummary {
        let data = try JSONSerialization.data(withJSONObject: [
            "id": id, "path": path, "digest": "digest-\(id)", "state": state
        ])
        return try JSONDecoder().decode(EditSummary.self, from: data)
    }

    private func request(_ id: Int, _ text: String) throws -> Event {
        let data = try JSONSerialization.data(withJSONObject: ["sequence": id, "kind": "user", "text": text])
        return try JSONDecoder().decode(Event.self, from: data)
    }

    func testRevisionsGroupByRequestAcrossFilesAndInterveningEdits() throws {
        let first = try edit(1, "rejected")
        let revised = try edit(4, "applied")
        let edits = try [edit(5), revised, edit(3), edit(2, path: "style.css"), first]
        let messages = try [request(10, "Change heading"), request(11, "Fix footer"),
                            request(12, ReviewRequest.revision(of: first, feedback: "Shorter").text),
                            request(13, ReviewRequest.revision(of: revised, feedback: "Use a verb").text)]
        func history(_ filter: ChangeHistory.Filter = .all, _ query: String = "") -> ChangeHistory {
            ChangeHistory(items: edits, sources: [1: 10, 2: 10, 3: 11, 4: 12, 5: 13],
                          messages: messages, offline: false, filter: filter, query: query)
        }
        XCTAssertEqual(history().versions["hero.html"]?.count, 4)
        XCTAssertEqual(history().groups.map(\.title), ["Change heading", "Fix footer"])
        XCTAssertEqual(history().groups.first?.rows.map(\.id), [5, 4, 2, 1])
        XCTAssertEqual(history(.pending, "verb").groups.first?.id, 10)
        XCTAssertEqual(history(.all, "CSS").groups.first?.rows.map(\.id), [2])
        XCTAssertEqual(history(.applied).groups.first?.rows.first?.parent, 1)
        XCTAssertEqual(history(.rejected).groups.first?.rows.map(\.id), [1])
        XCTAssertEqual(history(.pending, "#3").groups.map(\.id), [11])
        XCTAssertTrue(history(.applied, "footer").groups.isEmpty)
    }

    @MainActor
    func testDecidingOldPendingEditAfterThirtyTwoNewerDecisions() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching server.")
        }
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = root.appendingPathComponent("Site")
        try files.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let server = try await Workspace.connect(binary: URL(fileURLWithPath: path), root: project,
                                                 state: root.appendingPathComponent("state"), offline: true)
        do {
            try await exerciseOldDecision(server)
        } catch {
            await server.close()
            throw error
        }
        await server.close()
    }

    @MainActor
    private func exerciseOldDecision(_ server: Workspace) async throws {
        let session = UUID().uuidString
        try await server.open(session)
        try await server.enterReview(session)
        var after: Int64 = 0
        for n in 0...32 {
            let prompt = try Prompt(#":edit {"path":"page\#(n).txt","content":"new","preview":false}"#)
            try await server.send(prompt, to: session)
            var found: EditSummary?
            for _ in 0..<150 {
                let page = try await server.events(session, after: after)
                after = page.through
                found = page.edits?.first { $0.path == "page\(n).txt" }
                if found != nil { break }
                try await Task.sleep(for: .milliseconds(20))
            }
            let edit = try XCTUnwrap(found)
            if n > 0 {
                let diff = try await server.review(session, edit: edit)
                try await server.decide(diff, approve: false)
            }
        }
        let review = ReviewModel()
        let page = try await server.events(session, after: after)
        review.receive(page, messages: [], session: session, on: server)
        let oldest = try XCTUnwrap(review.items.first { $0.state == .pending })
        XCTAssertEqual(oldest.path, "page0.txt")
        review.select(oldest, session: session, on: server)
        for _ in 0..<150 where review.loading { try await Task.sleep(for: .milliseconds(20)) }
        let snapshot = try XCTUnwrap(review.displayed)
        await review.decide(snapshot, approve: false, on: server)
        XCTAssertNil(review.issue)
        XCTAssertEqual(review.current?.state, .rejected)
        XCTAssertEqual(review.pending, 0)
        let visible = review.recentIDs
        await review.loadHistory(session: session, on: server)
        XCTAssertNotNil(review.historyBefore)
        await review.loadHistory(session: session, on: server, more: true)
        XCTAssertEqual(review.recentIDs, visible)
        XCTAssertEqual(visible.count, 32)
        XCTAssertEqual(review.items.count, 33)
        XCTAssertNil(review.historyBefore)
        XCTAssertEqual(Set(review.items.map(\.id)).count, 33)
        XCTAssertFalse(review.canDecide(snapshot))
    }

    func testNoLineageByFilenameAloneOrMismatchedParent() throws {
        let first = try edit(1)
        let text = try ReviewRequest.revision(of: first, feedback: "Different").text
        let messages = try [request(7, text.replacingOccurrences(of: "digest-1", with: "wrong")),
                            request(8, text.replacingOccurrences(of: "hero.html", with: "other.html"))]
        let history = try ChangeHistory(items: [first, edit(2), edit(3), edit(4)], sources: [2: 7, 3: 8],
                                        messages: messages, offline: false, filter: .all, query: "")
        XCTAssertEqual(history.groups.count, 4)
        XCTAssertTrue(history.rows.values.allSatisfy { $0.parent == nil })
    }
}
