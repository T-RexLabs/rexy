import Foundation
import XCTest
@testable import RexyClient

final class ProjectSearchTests: XCTestCase {
    let root = Workspace.projectRoot(FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString))
    private let files = FileManager.default
    private let query = ProjectSearch(text: "Explore trails")

    override func tearDownWithError() throws {
        if files.fileExists(atPath: root.path) { try files.removeItem(at: root) }
    }

    private func write(_ text: String, to path: String) throws {
        let url = root.appendingPathComponent(path)
        try files.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: url)
    }

    func testLiteralTextCaseLineNumbersAndClipping() async throws {
        try write("notes\r\nEXPLORE TRAILS\r\n\r\nExplore trails · Explore trails", to: "archive/Menu.tsx")
        try write(String(repeating: "å", count: 300) + "Explore trails", to: "home/Menu.tsx")
        try write("Explore trails [a.b]\nExplore trails axb", to: "copy")
        let found = try await query.run(in: root)
        XCTAssertFalse(found.partial)
        XCTAssertEqual(found.hits.map(\.id), ["archive/Menu.tsx:2", "archive/Menu.tsx:4", "copy:1", "copy:2", "home/Menu.tsx:1"])
        XCTAssertEqual(found.hits.first?.match, "EXPLORE TRAILS")
        XCTAssertEqual(found.hits.last?.before, "…" + String(repeating: "å", count: 32))
        let exact = try await ProjectSearch(text: query.text, caseSensitive: true).run(in: root)
        XCTAssertEqual(exact.hits.map(\.id), Array(found.hits.dropFirst().map(\.id)))
        let literal = try await ProjectSearch(text: "[a.b]").run(in: root)
        XCTAssertEqual(literal.hits.map(\.id), ["copy:1"])
        let empty = try await ProjectSearch(text: "  ").run(in: root)
        XCTAssertTrue(empty.hits.isEmpty)
    }

    func testSearchBoundariesAndChangedSelection() async throws {
        for name in [".env", ".private/file", "build/file", "node_modules/file", "src/home"] {
            try write(query.text, to: name)
        }
        try write("binary\0" + query.text, to: "blob")
        try files.createSymbolicLink(at: root.appendingPathComponent("alias"), withDestinationURL: root.appendingPathComponent(".env"))
        let initial = try await query.run(in: root)
        XCTAssertEqual(initial.hits.map(\.id), ["src/home:1"])
        let hit = try XCTUnwrap(initial.hits.first)
        let unchanged = await query.isCurrent(hit, in: root)
        XCTAssertTrue(unchanged)
        try write("moved\n" + query.text, to: "src/home")
        let moved = await query.isCurrent(hit, in: root)
        XCTAssertFalse(moved)
        let refreshed = try await query.run(in: root)
        XCTAssertEqual(refreshed.hits.map(\.id), ["src/home:2"])
        try files.removeItem(at: root.appendingPathComponent("src"))
        try files.createSymbolicLink(at: root.appendingPathComponent("src"), withDestinationURL: root.appendingPathComponent(".private"))
        try write(query.text, to: ".private/home")
        let linked = await query.isCurrent(hit, in: root)
        XCTAssertFalse(linked)
    }

    func testReportsIncompleteScansAndCancels() async throws {
        try write(String(repeating: "a", count: 1_048_577), to: "large")
        try write(String(repeating: query.text + "\n", count: 101), to: "results")
        let result = try await query.run(in: root)
        XCTAssertTrue(result.partial)
        XCTAssertEqual(result.hits.count, 100)
        let small = try await query.run(in: root, byteLimit: 10)
        XCTAssertTrue(small.partial)
        XCTAssertTrue(small.hits.isEmpty)
        let cancelled = Task {
            withUnsafeCurrentTask { $0?.cancel() }
            return try await query.run(in: root)
        }
        do {
            _ = try await cancelled.value
            XCTFail("Cancelled scan returned results")
        } catch is CancellationError {}
    }
}
