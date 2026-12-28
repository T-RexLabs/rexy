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
        try await repo.switchBranch("other")
        let current = try await GitProject.read(root)
        XCTAssertEqual(current.branch, "other")
        try Data().write(to: root.appendingPathComponent("new file"))
        do { try await current.switchBranch("first"); XCTFail("Switched with dirty working tree") }
        catch is ClientError {}
        let dirty = try await GitProject.read(root)
        XCTAssertEqual(dirty.branch, "other")
        XCTAssertEqual(dirty.changed.count, 1)
    }
}
