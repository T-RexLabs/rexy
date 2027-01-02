import Foundation
import XCTest
@testable import RexyClient

final class ProjectNotesTests: XCTestCase {
    func testMatchPositionAndContinuationKeysSurviveTransportDecoding() throws {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let hit = #"{"path":"guide.md","revision":"R","match_offset":37,"text":"token","line":5}"#
        let results = try decoder.decode(ProjectNotes.Results.self, from: Data("""
            {"items":[\(hit)],"next_after":"guide.md","truncated":true}
            """.utf8))
        XCTAssertEqual(results.nextAfter, "guide.md")
        XCTAssertEqual(results.items.first?.matchOffset, 37)
        let outline = try decoder.decode(ProjectNotes.Outline.self, from: Data("""
            {"items":[],"next_offset":24,"revision":"R"}
            """.utf8))
        XCTAssertEqual(outline.nextOffset, 24)
        let page = try decoder.decode(ProjectNotes.Passage.self, from: Data("""
            {"content":"å","next_offset":2,"revision":"R"}
            """.utf8))
        XCTAssertEqual(page.nextOffset, page.content.utf8.count)
    }

    func testUnregisteredFolderAndStandaloneAreNotKnowledgeSources() async throws {
        guard let binary = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        let base = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: base) }
        let project = base.appendingPathComponent("Project")
        let folder = project.appendingPathComponent("knowledge")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try "Private".write(to: folder.appendingPathComponent("guide.md"), atomically: true, encoding: .utf8)
        for standalone in [false, true] {
            let server = try await Workspace.connect(binary: URL(fileURLWithPath: binary), root: project,
                state: base.appendingPathComponent(standalone ? "Chats" : "State"), offline: true, chatOnly: standalone)
            try await server.open("test")
            let reader = server.projectNotes(in: "test")
            do {
                let names = try await reader.collections()
                XCTAssertFalse(standalone)
                XCTAssertEqual(names, [])
            } catch {
                XCTAssertTrue(standalone)
                XCTAssertTrue(error.localizedDescription.contains("project conversation"))
            }
            do {
                _ = try await reader.results("project", query: "Private")
                XCTFail("Unregistered directories must stay unavailable")
            } catch is ClientError {}
            await server.close()
        }
    }
}
