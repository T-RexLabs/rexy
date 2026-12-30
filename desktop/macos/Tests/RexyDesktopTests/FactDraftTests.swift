import XCTest
@testable import RexyDesktop
import RexyClient

final class FactDraftTests: XCTestCase {
    func testBlankOversizeAndUnchangedAreNotChanges() throws {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let fact = try decoder.decode(RememberedFact.self, from: Data("""
            {"workspace":"scope","key":"a","text":"old","revision":2,"origin":"user","updated_at_ms":9}
            """.utf8))
        var draft = FactDraft(original: fact)
        XCTAssertFalse(draft.valid)
        draft.text = "  old  "
        XCTAssertFalse(draft.valid)
        draft.text = "  "
        XCTAssertFalse(draft.valid)
        draft.text = String(repeating: "å", count: 2048)
        XCTAssertTrue(draft.valid)
        draft.text += "a"
        XCTAssertFalse(draft.valid)
        draft.text = "new\u{0}content"
        XCTAssertFalse(draft.valid)
    }
}
