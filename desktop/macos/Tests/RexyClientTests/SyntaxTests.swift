import Foundation
import XCTest
@testable import RexyClient

final class SyntaxTests: XCTestCase {
    func testMultilineRangesUseUTF8AndSkipNewlines() throws {
        let text = "🍎 /*hi\nthere*/\nlet"
        let syntax = try XCTUnwrap(Syntax(text, output: Data("5 17 comment\n18 21 keyword\n".utf8)))
        XCTAssertEqual(syntax.lines[0]?.first?.bytes, 5..<9)
        XCTAssertEqual(syntax.lines[1]?.first?.bytes, 0..<7)
        XCTAssertEqual(syntax.lines[2]?.first?.bytes, 0..<3)
        XCTAssertNil(Syntax(text, output: Data("1 42 comment".utf8)))
    }

    func testBundledGrammar() async throws {
        guard let file = ProcessInfo.processInfo.environment["REXY_TEST_HIGHLIGHT"] else {
            throw XCTSkip("Set REXY_TEST_HIGHLIGHT to the syntax helper")
        }
        let binary = URL(fileURLWithPath: file)
        let result = await Syntax.parse("button { color: #fff; }", extension: "css", binary: binary)
        XCTAssertTrue(result?.lines[0]?.contains { $0.role == "property" } == true)
        let diff = UnifiedDiff("@@ -1 +1 @@\n-const title = 'old';\n+const title = 'new';")
        let highlighted = await Syntax.parseDiff(diff, extension: "js", binary: binary)
        XCTAssertNil(highlighted?.lines[0])
        for i in [1, 2] {
            XCTAssertTrue(highlighted?.lines[i]?.contains { $0.role == "keyword" && $0.bytes == 1..<6 } == true)
        }
        let unsupported = await Syntax.parse("test", extension: "txt", binary: binary)
        XCTAssertNil(unsupported)
    }
}
