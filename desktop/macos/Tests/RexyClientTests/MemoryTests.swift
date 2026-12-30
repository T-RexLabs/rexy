import Foundation
import XCTest
@testable import RexyClient

final class MemoryTests: XCTestCase {
    func testReviewedFactsAcrossChatsAndScopes() async throws {
        guard let binary = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        let base = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let state = base.appendingPathComponent("State")
        defer { try? FileManager.default.removeItem(at: base) }
        for personal in [true, false] {
            let folder = base.appendingPathComponent(personal ? "Chats" : "Project")
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let server = try await Workspace.connect(binary: URL(fileURLWithPath: binary), root: folder,
                state: state, offline: true, chatOnly: personal)
            try await server.open("test")
            let initial = try await server.facts(.saved("", offset: 0), in: "test")
            XCTAssertTrue(initial.items.isEmpty)
            try await server.changeFact(.add("Birch marker Åland"), in: "test")
            try await server.open("second")
            let page = try await server.facts(.saved("marker", offset: 0), in: "second")
            let original = try XCTUnwrap(page.items.first)
            XCTAssertEqual(original.workspace, page.owner)
            XCTAssertEqual(original.text, "Birch marker Åland")
            try await server.changeFact(.edit(original, "Birch marker Cedar"), in: "second")
            do {
                try await server.changeFact(.forget(original), in: "test")
                XCTFail("Stale deletion succeeded")
            } catch let error as ClientError {
                XCTAssertTrue(error.localizedDescription.contains("changed"))
            }
            let matches = try await server.facts(.preview("Birch?"), in: "test")
            let updated = try XCTUnwrap(matches.items.first)
            XCTAssertEqual(updated.revision, 2)
            XCTAssertEqual(updated.text, "Birch marker Cedar")
            try await server.send(Prompt("Birch?"), to: "test")
            var snapshot = try await server.facts(.last, in: "test")
            for _ in 0..<100 where snapshot.request == nil {
                try await Task.sleep(for: .milliseconds(50))
                snapshot = try await server.facts(.last, in: "test")
            }
            XCTAssertEqual(snapshot.items, [updated])
            let usage = try await server.latestContext("test")
            XCTAssertEqual(usage.memory, 1)
            try await server.changeFact(.forget(updated), in: "test")
            let current = try await server.facts(.preview("Birch?"), in: "second")
            XCTAssertTrue(current.items.isEmpty)
            let history = try await server.facts(.last, in: "test")
            XCTAssertEqual(history.items, snapshot.items)
            if personal { try await server.changeFact(.add("Chats only"), in: "test") }
            await server.close()
        }
    }
}
