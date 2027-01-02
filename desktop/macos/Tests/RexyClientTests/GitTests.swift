import XCTest
@testable import RexyClient

final class GitTests: XCTestCase {
    func testSwitchProtectsDirtyWorktree() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        _ = try await GitProject.git(root, ["init", "-b", "first"])
        _ = try await GitProject.git(root, ["-c","user.name=Tester","-c","user.email=test@example.invalid",
                                           "commit","--allow-empty","-m","fixture"])
        _ = try await GitProject.git(root, ["branch","other"])
        let repo = try await GitProject.read(root)
        XCTAssertEqual(repo.branch, "first")
        XCTAssertEqual(repo.worktrees.count, 1)
        do {
            try await repo.switchBranch("other") { true }
            XCTFail("Switched with a pending proposal")
        } catch is ClientError {}
        let blocked = try await GitProject.read(root)
        XCTAssertEqual(blocked.branch, "first")
        try await repo.switchBranch("other") { false }
        let current = try await GitProject.read(root)
        XCTAssertEqual(current.branch, "other")
        try Data().write(to: root.appendingPathComponent("new file"))
        do {
            try await current.switchBranch("first") { false }
            XCTFail("Switched with dirty working tree")
        } catch is ClientError {}
        let dirty = try await GitProject.read(root)
        XCTAssertEqual(dirty.branch, "other")
        XCTAssertEqual(dirty.changed.count, 1)
    }
}
