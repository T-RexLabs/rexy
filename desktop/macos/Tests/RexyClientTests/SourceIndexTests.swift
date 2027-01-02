import XCTest
@testable import RexyClient

final class SourceIndexTests: XCTestCase {
    func testSymbolsAndFind() async {
        let lines = ["public struct Panel {", "  private func layout() {", "    renderPanel()", "}"]
        XCTAssertEqual(SourceIndex(lines).symbols.map(\.name), ["Panel","layout"])
        let matches = await SourceIndex.matches("panel", in: lines)
        XCTAssertEqual(matches, [1,3])
    }

    func testUnequalHunksKeepEveryLineAndHeader() {
        let diff = UnifiedDiff("@@ -1,2 +1 @@\n-a\n-b\n+c\n@@ -5 +4 @@\n-d\n+e")
        let rows = DiffPair.align(diff.lines)
        XCTAssertEqual(rows.map(\.id), [0,1,2,4,5])
        XCTAssertNil(rows[2].after)
        XCTAssertEqual(rows[1].after?.text, "+c")
        XCTAssertEqual(rows[4].before?.old, 5)
    }
}
