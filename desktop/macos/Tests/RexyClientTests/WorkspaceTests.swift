import Foundation
import XCTest
@testable import RexyClient

final class WorkspaceTests: XCTestCase {
    func testProjectIdentityFollowsAliasesButRejectsOtherDirectories() throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = root.appendingPathComponent("Project")
        let alias = root.appendingPathComponent("Alias")
        try files.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        try files.createSymbolicLink(at: alias, withDestinationURL: project)

        let expected = try Workspace.DirectoryID(project)
        XCTAssertEqual(try Workspace.DirectoryID(alias), expected)
        XCTAssertNotEqual(try Workspace.DirectoryID(root), expected)
    }

    func testProjectAccessDoesNotFollowAReplacedFolder() throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = root.appendingPathComponent("Project")
        try files.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        var history = ProjectHistory()
        XCTAssertEqual(history.newChatAccess(in: project), .readOnly)
        history.rememberAccess(.editFiles, in: project)
        let saved = try JSONDecoder().decode(ProjectHistory.self, from: JSONEncoder().encode(history))
        XCTAssertEqual(saved.newChatAccess(in: project), .editFiles)
        let oldData = String(decoding: try JSONEncoder().encode(history), as: UTF8.self)
            .replacingOccurrences(of: "explicitAccess", with: "access")
        let old = try JSONDecoder().decode(ProjectHistory.self, from: Data(oldData.utf8))
        XCTAssertEqual(old.newChatAccess(in: project), .readOnly)
        try files.moveItem(at: project, to: root.appendingPathComponent("Old"))
        try files.createDirectory(at: project, withIntermediateDirectories: false)
        XCTAssertEqual(saved.newChatAccess(in: project), .readOnly)
    }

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

    func testMissingProviderDataDoesNotCreateAnEmptyHistory() async throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try files.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        do {
            _ = try await StoredMessages.read(binary: root.appendingPathComponent("unused"), sessions: root,
                                              project: root, connection: "chatgpt", id: UUID().uuidString, after: 0)
            XCTFail("Missing history must require recovery")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("backup"), error.localizedDescription)
        }
        XCTAssertEqual(try files.contentsOfDirectory(atPath: root.path), [])
    }

    func testOfflineServerRoundTrip() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching rexy-server executable.")
        }
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = root.appendingPathComponent("Sample project")
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        func connect(_ executable: String) async throws -> Workspace {
            try await Workspace.connect(
                binary: URL(fileURLWithPath: executable), root: project,
                state: root.appendingPathComponent("state"), offline: true
            )
        }

        let session = UUID().uuidString
        let server = try await connect(ProcessInfo.processInfo.environment["REXY_PREVIOUS_TEST_SERVER"] ?? path)
        let prompt = try Prompt("hello")
        do {
            try await server.send(prompt, to: session)
            XCTFail("Unopened sessions must not admit prompts")
        } catch is ClientError {}

        try await server.open(session)
        try await server.send(prompt, to: session)
        try await server.send(prompt, to: session)
        let history = try await conversation(server, session: session, awaiting: "Received: hello")
        XCTAssertEqual(history.messages.filter { $0.messageId == prompt.id }.count, 1)
        XCTAssertTrue(history.messages.contains { $0.text == "Received: hello" })
        let edit = try Prompt(#":edit {"path":"change.txt","content":"new","preview":false}"#)
        try await server.send(edit, to: session)

        let blocked = try await conversation(server, session: session, awaiting: "Plan mode blocks")
        XCTAssertTrue(blocked.messages.contains { $0.text?.contains("Plan mode blocks") == true })
        XCTAssertFalse(FileManager.default.fileExists(atPath: project.appendingPathComponent("change.txt").path))
        await server.close()

        let reopened = try await connect(path)
        let saved = try await reopened.sessions()
        XCTAssertEqual(saved.map(\.id), [session])
        try await reopened.open(session)
        let page = try await reopened.events(session, after: 0)
        XCTAssertEqual(page.mode, "plan")
        XCTAssertTrue(page.events.contains { $0.messageId == prompt.id })
        try await reopened.rename(session, title: "Offline review")
        let updated = try await reopened.sessions()
        XCTAssertEqual(updated.first?.title, "Offline review")
        try await reopened.enterReview(session)
        let reviewing = try await reopened.events(session, after: page.through)
        XCTAssertEqual(reviewing.mode, "review")
        await reopened.close()
    }

    private func conversation(_ server: Workspace, session: String, awaiting reply: String) async throws -> Transcript {
        var history = Transcript()
        for _ in 0..<100 {
            let page = try await server.events(session, after: history.cursor)
            history.receive(page)
            if history.messages.contains(where: {
                $0.kind == "assistant" && $0.text?.contains(reply) == true
            }) {
                return history
            }
            try await Task.sleep(for: .milliseconds(50))
        }
        throw ClientError("The offline provider did not return the expected reply.")
    }
}

extension WorkspaceTests {
    func testImageAdmissionReachesOfflineCapabilityCheck() async throws {
        guard let executable = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching rexy-server executable.")
        }
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = root.appendingPathComponent("project")
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let server = try await Workspace.connect(binary: URL(fileURLWithPath: executable), root: project,
                                                  state: root.appendingPathComponent("state"), offline: true)
        do {
            let session = UUID().uuidString
            try await server.open(session)
            let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
            let prompt = try Prompt("Describe [Image #1]", images: [png])
            do {
                try await server.send(prompt, to: session)
                XCTFail("Offline model silently accepted an image")
            } catch is CancellationError {
                throw CancellationError()
            } catch {
                XCTAssertTrue(error.localizedDescription.contains("image-capable"), error.localizedDescription)
            }
            let page = try await server.events(session, after: 0)
            XCTAssertFalse(page.events.contains { $0.messageId == prompt.id })
        } catch {
            await server.close()
            throw error
        }
        await server.close()
    }
}

extension WorkspaceTests {
    func testCloseFromDifferentWorkerAfterFastExit() async throws {
        let root = FileManager.default.temporaryDirectory
        let connection = try await Task.detached {
            try Connection(binary: URL(fileURLWithPath: "/usr/bin/true"), workspace: root,
                           state: root, offline: true)
        }.value
        try await Task.sleep(for: .milliseconds(100))
        await connection.close()
        await connection.close()
    }
}
