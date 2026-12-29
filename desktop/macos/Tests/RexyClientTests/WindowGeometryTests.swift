#if canImport(CoreGraphics)
import CoreGraphics
#endif
import Foundation
import RexyClient
import XCTest

final class WindowGeometryTests: XCTestCase {
    let screen = CGRect(x: -1580, y: -90, width: 1200, height: 800)
    let viewport = CGSize(width: 600, height: 400)

    func testIndexHandlesBandEdgesAndNestedTies() throws {
        let geometry = try XCTUnwrap(WindowGeometry(screen))
        let parent = try XCTUnwrap(geometry.control(role: "AXToolbar", screenFrame: screen, depth: 1))
        let target = try XCTUnwrap(geometry.control(role: "AXButton",
            screenFrame: CGRect(x: screen.minX, y: screen.minY + 399, width: 120, height: 12), depth: 3))
        let controls = WindowControls(geometry: geometry, elements: Array(repeating: parent, count: 79) + [target])
        for y in 398...412 {
            let hit = controls.hit(CGPoint(x: 12, y: y), in: screen.size)
            XCTAssertEqual(hit?.tag, (399..<411).contains(y) ? "AXButton" : nil)
        }
        XCTAssertNil(controls.hit(CGPoint(x: 20, y: CGFloat.nan), in: screen.size))
    }

    func testMatchRequiresOneWindowAndClipsToItsBounds() throws {
        let geometry = try XCTUnwrap(WindowGeometry(screen))
        let sibling = screen.offsetBy(dx: 2, dy: 0)
        XCTAssertEqual(geometry.uniqueMatch([.null, sibling]), 1)
        XCTAssertNil(geometry.uniqueMatch([screen, sibling]))
        XCTAssertNil(geometry.uniqueMatch([screen.offsetBy(dx: 3, dy: 0)]))
        XCTAssertNil(WindowGeometry(.zero))
        XCTAssertNil(WindowGeometry(CGRect(x: CGFloat.nan, y: 1, width: 20, height: 30)))
        XCTAssertEqual(geometry.fitted(in: CGSize(width: 600, height: 650)), viewport)
        XCTAssertEqual(geometry.fitted(in: CGSize(width: 900, height: 400)), viewport)
        let clipped = try XCTUnwrap(geometry.control(role: "AXButton",
            screenFrame: CGRect(x: -1590, y: -110, width: 90, height: 60), depth: 2))
        XCTAssertEqual(clipped.frame, CGRect(x: 0, y: 0, width: 80, height: 40))
        for role in ["AXSecureTextField", "AXLabel\nprivate", "AXLabel\n", "Button"] {
            XCTAssertNil(geometry.control(role: role, screenFrame: screen, depth: 1))
        }
        XCTAssertNil(geometry.control(role: "AXButton", screenFrame: .init(x: 0, y: 0, width: 20, height: 20), depth: 1))
    }

    func testHitUsesDeepestUnambiguousRoleAndKeepsLocalUnitsThroughUndo() throws {
        let geometry = try XCTUnwrap(WindowGeometry(screen))
        let parent = try XCTUnwrap(geometry.control(role: "AXToolbar", screenFrame: screen, depth: 1))
        let button = try XCTUnwrap(geometry.control(role: "AXButton",
            screenFrame: CGRect(x: -1480, y: 10, width: 100, height: 60), depth: 2))
        let point = CGPoint(x: 60, y: 65)
        let ambiguous = WindowControls(geometry: geometry, elements: [parent, button, button])
        XCTAssertNil(ambiguous.hit(point, in: viewport))
        let controls = WindowControls(geometry: geometry, elements: [parent, button])
        let target = try XCTUnwrap(controls.hit(point, in: viewport))
        XCTAssertEqual(target.tag, "AXButton")
        XCTAssertEqual(target.bounds, CGRect(x: 50, y: 50, width: 50, height: 30))
        var history = SelectionHistory()
        history.record(target)
        history.record(target.moved(by: CGSize(width: 10, height: -15)))
        history.undo()
        history.resize(to: screen.size)
        XCTAssertEqual(history.current?.bounds, button.frame)
        history.redo()
        let moved = try XCTUnwrap(history.current)
        XCTAssertEqual(moved.offset, CGSize(width: 20, height: -30))
        let note = Annotation(tabID: UUID(), surfaceID: UUID(), selection: moved, bundleID: "com.example.Editor")
        XCTAssertEqual(note.text, "com.example.Editor · Mac window AXButton in 1200 × 800 pt · window x, y, width, height (100, 100, 100, 60). Proposed offset (20, -30) pt.")
        XCTAssertThrowsError(try ReviewRequest.offlineMove(message: note.text, path: "app.css",
                                                           selector: "button", selection: moved))
        XCTAssertNoThrow(try ReviewRequest.proposal(message: note.text, path: "Views/Editor.swift"))
    }

    func testAccessibilityOnlyNoteHasNoStaleSurfaceOrProposedMove() throws {
        let geometry = try XCTUnwrap(WindowGeometry(screen))
        var control = try XCTUnwrap(geometry.control(role: "AXProgressIndicator",
            screenFrame: CGRect(x: -1480, y: 148, width: 380, height: 20), depth: 2))
        control.localLabel = "Local label"
        let selection = try XCTUnwrap(SurfaceSelection(control: control, windowSize: screen.size, viewport: screen.size))
        let note = Annotation(tabID: UUID(), surfaceID: nil, selection: selection, bundleID: "com.example.Test")
        XCTAssertNil(note.surfaceID)
        XCTAssertNil(note.image)
        XCTAssertEqual(note.label, "Progress Indicator · Local label")
        XCTAssertEqual(note.text, "com.example.Test · Mac window AXProgressIndicator in 1200 × 800 pt · window x, y, width, height (100, 238, 380, 20) pt.")
    }

    func testScaledRegionLabelMatchesAttachedGeometry() throws {
        let selection = try XCTUnwrap(SurfaceSelection(
            region: CGRect(x: 96.5, y: 88.5, width: 100.4, height: 35.9),
            viewport: viewport, sourceSize: screen.size, unit: .window))
        let note = Annotation(tabID: UUID(), surfaceID: UUID(), selection: selection, bundleID: nil)
        XCTAssertEqual(note.label, "Region · 201 × 72")
        XCTAssertTrue(note.text.hasSuffix("(193, 177, 201, 72) pt."))
        XCTAssertNil(note.image)
    }

    func testRegionNeedsNoControlAndDoesNotIncludeUntrustedAppMetadata() throws {
        let region = try XCTUnwrap(SurfaceSelection(region: CGRect(x: 100, y: 80, width: -140, height: -30),
            viewport: viewport, sourceSize: screen.size, unit: .window))
        let note = Annotation(tabID: UUID(), surfaceID: UUID(), selection: region, bundleID: "bad\nprivate")
        XCTAssertEqual(note.text, "Mac window Region in 1200 × 800 pt · window x, y, width, height (0, 100, 200, 60) pt.")
        XCTAssertEqual(region.moved(by: viewport), region)
        XCTAssertEqual(region.resized(to: screen.size).summary, region.summary)
    }
}
