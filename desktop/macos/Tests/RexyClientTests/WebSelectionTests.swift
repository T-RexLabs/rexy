#if canImport(CoreGraphics)
import CoreGraphics
#endif
import Foundation
import XCTest
import RexyClient

final class WebSelectionTests: XCTestCase {
    private let size = CGSize(width: 600, height: 400)
    private let drag = CGSize(width: -15, height: 20)

    func testScaledPreviewPreservesCSSCoordinatesForChat() throws {
        let selection = try XCTUnwrap(SurfaceSelection(
            tag: "h1", geometry: [100, 120, 400, 60, 1200, 800], viewport: size, offset: drag
        ))
        XCTAssertEqual(selection.bounds, CGRect(x: 50, y: 60, width: 200, height: 30))
        XCTAssertEqual(selection.offset, drag)
        XCTAssertTrue(selection.summary.contains("(-30, 40) CSS px"))
    }

    func testElementNameLimitRemainsASCIIOnly() {
        let valid = "a" + String(repeating: "b", count: 40)
        for tag in [valid, "h1", "x-label", "", valid + "c", "-div", "a_", "Text", "aé", "a\n"] {
            let selection = SurfaceSelection(tag: tag, geometry: [0, 0, 40, 40, 600, 400], viewport: size, offset: .zero)
            XCTAssertEqual(selection != nil, [valid, "h1", "x-label"].contains(tag), tag)
        }
    }

    func testInvalidOrInvisibleTargetsHaveNoAttachment() {
        let geometry: [CGFloat] = [10, 20, 200, 30, 600, 400]
        XCTAssertNil(SurfaceSelection(tag: "p\nnew instruction", geometry: geometry, viewport: size, offset: drag))
        for invalid in [[], [10, 20, 1, 1, 0, 0], [.nan, 10, 1, 1, 20, 20], [700, 0, 1, 1, 600, 400]] as [[CGFloat]] {
            XCTAssertNil(SurfaceSelection(tag: "p", geometry: invalid, viewport: size, offset: drag))
        }
    }
}
