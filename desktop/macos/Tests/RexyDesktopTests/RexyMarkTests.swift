import SwiftUI
import XCTest
@testable import RexyDesktop

final class RexyMarkTests: XCTestCase {
    func testChatSizeKeepsTailEyeJawAndSeparateFeet() {
        let path = RexyMark().path(in: CGRect(x: 0, y: 0, width: 24, height: 20))
        func ink(_ x: CGFloat, _ y: CGFloat) -> Bool {
            path.contains(CGPoint(x: x + 0.5, y: y + 0.5), eoFill: true)
        }
        XCTAssertTrue(ink(1, 7))
        XCTAssertFalse(ink(14, 3))
        XCTAssertTrue(ink(17, 4))
        XCTAssertFalse(ink(18, 6))
        XCTAssertTrue(ink(18, 7))
        XCTAssertTrue(ink(7, 19))
        XCTAssertFalse(ink(10, 19))
        XCTAssertTrue(ink(13, 19))
    }
}
