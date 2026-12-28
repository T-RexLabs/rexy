import XCTest
@testable import RexyClient

final class ConversationTests: XCTestCase {
    func testActivityDoesNotMergeAcrossAnswers() throws {
        let events = try JSONDecoder().decode([Event].self, from: Data("""
        [{"sequence":1,"kind":"tool"},{"sequence":2,"kind":"tool"},
         {"sequence":3,"kind":"assistant"},{"sequence":4,"kind":"tool"}]
        """.utf8))
        let rows = ConversationRow.group(events)
        XCTAssertEqual(rows.map(\.id), [1,3,4])
        XCTAssertEqual(rows.map { $0.operations.count }, [2,0,1])
    }

    func testReferencesStayInsideProject() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        try Data().write(to: root.appendingPathComponent("hero.tsx"))
        try FileManager.default.createSymbolicLink(atPath: root.appendingPathComponent("exit").path,
                                                   withDestinationPath: "/etc")
        XCTAssertNotNil(WorkspaceReference.file("hero.tsx", root: root))
        XCTAssertNil(WorkspaceReference.file("exit/hosts", root: root))
        XCTAssertNil(WorkspaceReference.file("../hero.tsx", root: root))
        XCTAssertNil(WorkspaceReference.link("https://key@host.com"))
        XCTAssertNil(WorkspaceReference.link("javascript:alert(1)"))
        XCTAssertEqual(WorkspaceReference.link("localhost:3000")?.scheme, "http")
        XCTAssertEqual(WorkspaceReference.link("src/Hero.tsx")?.scheme, "rexy-file")
    }
}
