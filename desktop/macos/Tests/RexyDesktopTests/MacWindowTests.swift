import AppKit
import RexyClient
import XCTest
@testable import RexyDesktop

final class MacWindowTests: XCTestCase {
    private func sample(_ rect: CGRect) throws -> WindowFrame {
        let context = try XCTUnwrap(CGContext(data: nil, width: 4, height: 4, bitsPerComponent: 8,
            bytesPerRow: 16, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        return WindowFrame(image: try XCTUnwrap(context.makeImage()),
                           geometry: try XCTUnwrap(WindowGeometry(rect)), canMatchControls: true)
    }

    @MainActor
    func testRegionWithoutAccessibilityFreezesAndIgnoresDisconnectedFrames() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        tabs.show(.app)
        let tab = tabs.active
        let model = tabs.appWindow
        let capture = WindowCapture()
        model.connect(capture)
        let emit = try XCTUnwrap(capture.receive)
        let first = try sample(CGRect(x: -100, y: 30, width: 800, height: 600))
        let second = try sample(CGRect(x: 0, y: 0, width: 1000, height: 700))
        emit(.sharing(WindowSource(pid: 99, bundleID: "com.example.Editor", name: "Private")))
        emit(.frame(first))
        model.freeze(trusted: false) { _, _ in XCTFail("No AX request expected"); return nil }
        model.annotate()
        XCTAssertEqual(model.tool, .region)
        emit(.frame(second))
        XCTAssertEqual(model.frame?.geometry, first.geometry)
        XCTAssertEqual(model.geometry, first.geometry)
        var attachment: Annotation?
        model.pick(start: CGPoint(x: 25, y: 20), delta: CGSize(width: 50, height: 40),
                   in: CGSize(width: 400, height: 300)) {
            attachment = model.annotation(tabID: tab.id, selection: $0)
        }
        let note = try XCTUnwrap(attachment)
        XCTAssertTrue(note.context.contains("(50, 40, 100, 80) pt"))
        XCTAssertFalse(note.context.contains("Private"))
        tabs.show(.changes)
        XCTAssertTrue(model.frozen)
        tabs.select(tab)
        model.resume()
        XCTAssertEqual(model.frame?.geometry, second.geometry)
        XCTAssertNotEqual(model.surfaceID, note.surfaceID)
        XCTAssertNil(model.history.current)
        let next = WindowCapture()
        model.connect(next)
        emit(.frame(first))
        emit(.ended("Stale callback"))
        XCTAssertTrue(model.active)
        XCTAssertNil(model.frame)
        next.receive?(.frame(second))
        tabs.close(tab)
        XCTAssertNil(next.receive)
        XCTAssertFalse(model.active)
        XCTAssertNil(model.frame)
        XCTAssertNil(model.source)
        XCTAssertNil(model.geometry)
    }

    @MainActor
    func testWindowMovedDuringInspectionKeepsOnlyTheFrozenRegionSurface() async throws {
        let model = MacWindowModel()
        let capture = WindowCapture()
        model.connect(capture)
        defer { model.stop() }
        let rect = CGRect(x: 0, y: 0, width: 800, height: 600)
        let first = try sample(rect)
        let moved = try sample(rect.offsetBy(dx: 30, dy: 20))
        capture.receive?(.sharing(WindowSource(pid: 77, bundleID: "org.test.Editor", name: "Editor")))
        capture.receive?(.frame(first))
        model.freeze(trusted: true) { _, geometry in
            WindowControls(geometry: geometry, elements: [])
        }
        // Deliver the new position before yielding the main actor to the AX result.
        capture.receive?(.frame(moved))
        for _ in 0..<100 where model.inspecting { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertFalse(model.inspecting)
        XCTAssertNil(model.controls)
        XCTAssertEqual(model.tool, .region)
        XCTAssertEqual(model.frame?.geometry, first.geometry)
        XCTAssertEqual(model.geometry, first.geometry)
        model.resume()
        XCTAssertEqual(model.frame?.geometry, moved.geometry)
    }

    @MainActor
    func testControlHoverMoveAndCommentStayOnFrozenSurface() async throws {
        let model = MacWindowModel()
        let capture = WindowCapture()
        model.connect(capture)
        defer { model.stop() }
        let frame = try sample(CGRect(x: 20, y: 20, width: 800, height: 600))
        capture.receive?(.sharing(WindowSource(pid: 77, bundleID: "org.test.Editor", name: "Editor")))
        capture.receive?(.frame(frame))
        model.freeze(trusted: true) { _, geometry in
            guard let button = geometry.control(role: "AXButton",
                screenFrame: CGRect(x: 60, y: 60, width: 120, height: 40), depth: 2) else { return nil }
            return WindowControls(geometry: geometry, elements: [button])
        }
        model.annotate()
        for _ in 0..<100 where model.inspecting { try await Task.sleep(for: .milliseconds(10)) }
        let size = CGSize(width: 400, height: 300)
        let point = CGPoint(x: 30, y: 30)
        model.highlight(point, in: size)
        XCTAssertEqual(model.hover?.tag, "AXButton")
        model.pick(start: point, delta: CGSize(width: 10, height: 8), in: size) { _ in XCTFail() }
        let value = try XCTUnwrap(model.history.current)
        XCTAssertEqual(value.sourceOffset, CGSize(width: 20, height: 16))
        model.nudge(CGSize(width: -1, height: 0))
        model.undo()
        XCTAssertEqual(model.history.current, value)
        model.tool = .comment
        var comment: SurfaceSelection?
        model.pick(start: point, delta: .zero, in: size) { comment = $0 }
        XCTAssertEqual(comment?.tag, "AXButton")
        capture.receive?(.ended("Window closed"))
        XCTAssertNil(model.controls)
        XCTAssertNil(model.frame)
        XCTAssertFalse(model.picking)
        XCTAssertEqual(model.issue, "Window closed")
    }
}
