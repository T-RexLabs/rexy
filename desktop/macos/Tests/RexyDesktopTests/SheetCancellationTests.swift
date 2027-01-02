import AppKit
import XCTest
@testable import RexyDesktop

final class SheetCancellationTests: XCTestCase {
    private final class Sheet: NSWindow {
        var received = [String]()
        override func performKeyEquivalent(with event: NSEvent) -> Bool {
            received.append(event.charactersIgnoringModifiers ?? "")
            return true
        }
    }

    @MainActor
    func testOnlyBackdropClickUsesCancelAndConsumesTheClick() throws {
        _ = NSApplication.shared
        let parent = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 900, height: 600),
                              styleMask: .titled, backing: .buffered, defer: false)
        let sheet = Sheet(contentRect: CGRect(x: 0, y: 0, width: 320, height: 200),
                          styleMask: .titled, backing: .buffered, defer: false)
        parent.orderBack(nil)
        parent.beginSheet(sheet)
        defer { parent.endSheet(sheet); parent.orderOut(nil) }
        func click(_ window: NSWindow) throws -> NSEvent {
            try XCTUnwrap(NSEvent.mouseEvent(with: .leftMouseDown, location: CGPoint(x: 10, y: 10),
                modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber,
                context: nil, eventNumber: 1, clickCount: 1, pressure: 1))
        }
        XCTAssertNotNil(SheetCancellation.handle(try click(sheet)))
        XCTAssertTrue(sheet.received.isEmpty)
        XCTAssertNil(SheetCancellation.handle(try click(parent)))
        XCTAssertEqual(sheet.received, ["\u{1b}"])
    }
}
