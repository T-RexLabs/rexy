import Foundation
import XCTest
@testable import RexyClient

final class WorkspaceTests: XCTestCase {
    func testPromptLimitCountsUTF8Bytes() throws {
        XCTAssertThrowsError(try Prompt(" \n "))
        let limit = String(repeating: "🌋", count: 1024)
        XCTAssertEqual(try Prompt(limit).text, limit)
        XCTAssertThrowsError(try Prompt(limit + "!"))
    }

    func testReplayAndDraftReplacement() throws {
        func page(_ json: String) throws -> EventPage {
            try JSONDecoder().decode(EventPage.self, from: Data(json.utf8))
        }

        var history = Transcript()
        let first = try page(#"{"through":3,"more":false,"events":[{"sequence":2,"kind":"user","text":"Hello"}]}"#)
        history.receive(first)
        history.receive(first)
        history.receive(try page(#"{"through":3,"more":false,"events":[],"draft":"Hel"}"#))
        XCTAssertEqual(history.draft, "Hel")
        history.receive(try page(#"{"through":5,"more":false,"events":[{"sequence":4,"kind":"assistant","text":"Hello!"}]}"#))
        history.receive(first)
        XCTAssertNil(history.draft)
        XCTAssertEqual(history.cursor, 5)
        XCTAssertEqual(history.messages.map(\.sequence), [2, 4])
    }

    func testOfflineServerRoundTrip() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching rexy-server executable.")
        }
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = root.appendingPathComponent("Sample project")
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        func connect() async throws -> Workspace {
            try await Workspace.connect(
                binary: URL(fileURLWithPath: path), root: project,
                state: root.appendingPathComponent("state"), offline: true
            )
        }

        let session = UUID().uuidString
        let server = try await connect()
        let prompt = try Prompt("hello")
        do {
            try await server.send(prompt, to: session)
            XCTFail("Unopened sessions must not admit prompts")
        } catch is ClientError {}

        try await server.open(session)
        try await server.send(prompt, to: session)
        try await server.send(prompt, to: session)
        var history = Transcript()
        for _ in 0..<100 {
            let page = try await server.events(session, after: history.cursor)
            history.receive(page)
            if history.messages.contains(where: { $0.kind == "assistant" }) { break }
            try await Task.sleep(for: .milliseconds(50))
        }
        XCTAssertEqual(history.messages.filter { $0.messageId == prompt.id }.count, 1)
        XCTAssertTrue(history.messages.contains { $0.text == "Received: hello" })
        await server.close()

        let reopened = try await connect()
        let saved = try await reopened.sessions()
        XCTAssertEqual(saved.map(\.id), [session])
        try await reopened.open(session)
        let page = try await reopened.events(session, after: 0)
        XCTAssertEqual(page.mode, "plan")
        XCTAssertTrue(page.events.contains { $0.messageId == prompt.id })
        await reopened.close()
    }
}
