import XCTest
@testable import RexyDesktop

final class ProviderKeyFileTests: XCTestCase {
    func testReadsOnlySelectedKeyWithoutExecutingOrFollowingLinks() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let env = root.appendingPathComponent(".env")
        let contents = """
        OPENAI_BASE_URL=https://example.invalid
        # OPENAI_API_KEY=comment
        export OPENAI_API_KEY = "fixture-A"
        ANTHROPIC_API_KEY='fixture-B'
        """
        try contents.write(to: env, atomically: true, encoding: .utf8)
        XCTAssertEqual(try ProviderKeyFile.read(env, for: .openai), "fixture-A")
        XCTAssertEqual(try ProviderKeyFile.read(env, for: .anthropic), "fixture-B")
        XCTAssertThrowsError(try ProviderKeyFile.read(env, for: .chatgpt))
        for bad in ["", "OTHER=fixture", "OPENAI_API_KEY=$TOKEN", "OPENAI_API_KEY='fixture",
                    "OPENAI_API_KEY=fixture\nOPENAI_API_KEY=other", "OPENAI_API_KEY=with space",
                    contents + String(repeating: "x", count: 65536)] {
            try bad.write(to: env, atomically: true, encoding: .utf8)
            XCTAssertThrowsError(try ProviderKeyFile.read(env, for: .openai)) { error in
                XCTAssertFalse(error.localizedDescription.contains("fixture"))
            }
        }
        let target = root.appendingPathComponent("other")
        try contents.write(to: target, atomically: true, encoding: .utf8)
        try FileManager.default.removeItem(at: env)
        try FileManager.default.createSymbolicLink(at: env, withDestinationURL: target)
        XCTAssertThrowsError(try ProviderKeyFile.read(env, for: .openai))
    }
}
