#if canImport(CoreGraphics)
import CoreGraphics
#endif
import Foundation
import XCTest
import RexyClient

final class AnnotationTests: XCTestCase {
    let size = CGSize(width: 600, height: 400)

    func testFloatingToolsAvoidBottomSelectionAndRespectSideMargins() throws {
        for (x, y, expected) in [(240, 340, true), (15, 340, false), (240, 20, false)] {
            let frame = CGRect(x: x, y: y, width: 60, height: 30)
            let area = try XCTUnwrap(SurfaceSelection(region: frame, viewport: size, sourceSize: size))
            XCTAssertEqual(area.prefersTopPalette(in: size), expected)
        }
    }

    func testNudgeMeasuresSourceUnitsEvenWhenResized() throws {
        let web = try XCTUnwrap(SurfaceSelection(tag: "p", geometry: [100, 100, 40, 40, 1200, 800],
                                                  viewport: size, offset: .zero))
        let step = CGSize(width: 1, height: -1)
        XCTAssertEqual(web.nudged(by: step).sourceOffset, step)
        XCTAssertEqual(web.resized(to: CGSize(width: 300, height: 160)).nudged(by: step).sourceOffset, step)
    }

    func testEmptyNotesDoNotIntroduceExtraSeparators() {
        let empty = Annotation(tabID: UUID(), control: "")
        let pin = Annotation(tabID: UUID(), control: "Button")
        XCTAssertEqual(Annotation.message("", with: [empty, pin, empty]), "Button")
        XCTAssertEqual(Annotation.message("Hi", with: []), "Hi")
    }

    func testRegionClipsReverseDragInScaledViewport() throws {
        let area = CGRect(x: 200, y: 120, width: -250, height: -80)
        let region = try XCTUnwrap(SurfaceSelection(region: area, viewport: size, sourceSize: CGSize(width: 1200, height: 800)))
        XCTAssertEqual(region.bounds, CGRect(x: 0, y: 40, width: 200, height: 80))
        XCTAssertTrue(region.summary.contains("(0, 80, 400, 160) CSS px"))
        XCTAssertFalse(region.summary.contains("offset"))
        XCTAssertNil(SurfaceSelection(region: CGRect(x: 0, y: 0, width: 4, height: 6), viewport: size, sourceSize: size))
        XCTAssertEqual(region.moved(by: size), region)
    }

    func testMoveClampsAtEdgeAndNewEditDropsRedo() throws {
        let first = try XCTUnwrap(SurfaceSelection(tag: "nav", geometry: [100, 100, 200, 80, 600, 400],
                                               viewport: size, offset: .zero))
        var history = SelectionHistory()
        history.record(first)
        history.record(first.moved(by: size))
        XCTAssertEqual(history.current?.offset, CGSize(width: 300, height: 220))
        history.undo()
        XCTAssertEqual(history.current, first)
        history.undo()
        XCTAssertNil(history.current)
        history.redo()
        XCTAssertTrue(history.canRedo)
        history.record(first.moved(by: CGSize(width: -150, height: 4)))
        XCTAssertFalse(history.canRedo)
        XCTAssertEqual(history.current?.delta, "(-100, 4)")
    }

    func testNotesPreserveOrderAndStripPrivateURLComponents() throws {
        let region = try XCTUnwrap(SurfaceSelection(region: CGRect(x: 12, y: 24, width: 36, height: 48),
                                                viewport: size, sourceSize: size))
        var web = Annotation(tabID: UUID(), surfaceID: UUID(), selection: region,
                             origin: URL(string: "https://user:secret@example.com:8443/private?token=a#hash"))
        web.note = "Align with header"
        let mac = Annotation(tabID: UUID(), control: "Mac control AXButton")
        let message = Annotation.message("Compare", with: [web, mac])
        XCTAssertEqual(message, """
        Compare

        https://example.com:8443 · Web region in 600 × 400 · x, y, width, height (12, 24, 36, 48) CSS px.
        Note: Align with header

        Mac control AXButton
        """)
        web.note = String(repeating: "🌋", count: 1024)
        XCTAssertThrowsError(try Prompt(Annotation.message("", with: [web])))
    }
}

extension AnnotationTests {
    func testResizeKeepsSourceAndLabelPrivate() throws {
        let view = CGSize(width: 300, height: 200)
        var first = try XCTUnwrap(SurfaceSelection(tag: "h1", geometry: [100, 100, 200, 80, 600, 400],
                                                   viewport: view, offset: .zero))
        first.localLabel = "Local headline"
        let corner = try XCTUnwrap(first.corner(at: CGPoint(x: 50, y: 50)))
        let next = first.resize(corner: corner, by: CGSize(width: -15, height: 5))
        XCTAssertEqual(first.sourceFrame, next.sourceFrame)
        XCTAssertEqual(next.proposedSize, CGSize(width: 230, height: 70))
        XCTAssertEqual(next.resized(to: CGSize(width: 600, height: 400)).destination.size, next.proposedSize)
        XCTAssertThrowsError(try ReviewRequest.offlineMove(message: "", path: "x.css", selector: "h1", selection: next))
        var pin = Annotation(tabID: UUID(), surfaceID: UUID(), selection: next, origin: nil)
        XCTAssertTrue(pin.label.contains("Local headline"))
        XCTAssertFalse(pin.text.contains("Local headline"))
        pin.includeLabel = true
        XCTAssertTrue(pin.text.contains("Local headline"))
    }
}
