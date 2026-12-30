import AppKit
import RexyClient
import XCTest
@testable import RexyDesktop

@MainActor
final class WindowInspectionTests: XCTestCase {
    private typealias Box = WindowInspection.Checkbox

    private func sample(_ x: CGFloat = -80) throws -> WindowFrame {
        let context = try XCTUnwrap(CGContext(data: nil, width: 4, height: 4, bitsPerComponent: 8,
            bytesPerRow: 16, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        let rect = CGRect(x: x, y: 80, width: 600, height: 400)
        return WindowFrame(image: try XCTUnwrap(context.makeImage()),
                           geometry: try XCTUnwrap(WindowGeometry(rect)), canMatchControls: true)
    }

    private func source() -> WindowSource {
        WindowSource(pid: 88, bundleID: "test.spruce", name: "Sample", windowID: 47,
                     process: nil)
    }

    private func waitForResult(_ model: MacWindowModel) async throws {
        for _ in 0..<500 where model.inspectingCheckboxes && model.observation == nil {
            try await Task.sleep(for: .milliseconds(5))
        }
    }

    func testAmbiguousAndOffscreenBoxesAreNotTargets() throws {
        let rect = CGRect(x: 10, y: 20, width: 100, height: 22)
        let boxes = [Box(frame: rect, checked: false, canPress: true),
                     Box(frame: rect.offsetBy(dx: 2, dy: 2), checked: true, canPress: true),
                     Box(frame: rect.offsetBy(dx: -20, dy: 0), checked: false, canPress: false)]
        let result = WindowInspection(source: source(), geometry: try sample().geometry, boxes: boxes)
        XCTAssertTrue(result.boxes.isEmpty)
    }

    func testDryRunDoesNotStartAnnotationsAndExpiresOnMove() async throws {
        let model = MacWindowModel(), capture = WindowCapture()
        model.connect(capture)
        defer { model.stop() }
        let emit = try XCTUnwrap(capture.receive)
        emit(.sharing(source()))
        emit(.frame(try sample()))
        model.inspectCheckboxes(trusted: false) { _, _ in XCTFail("Untrusted"); return nil }
        XCTAssertFalse(model.frozen)
        let box = Box(frame: CGRect(x: 20, y: 40, width: 140, height: 24), checked: false, canPress: true)
        model.inspectCheckboxes(trusted: true) { WindowInspection(source: $0, geometry: $1, boxes: [box]) }
        try await waitForResult(model)
        let result = try XCTUnwrap(model.observation)
        model.selectCheckbox(box.id)
        XCTAssertEqual(model.selectedBox?.summary, "Checkbox · Off · Would turn on")
        XCTAssertEqual(box.scaled(from: result.geometry.screen.size, to: CGSize(width: 300, height: 200)),
                       CGRect(x: 10, y: 20, width: 70, height: 12))
        model.annotate()
        XCTAssertFalse(model.picking)
        XCTAssertNil(model.controls)
        XCTAssertNil(model.history.current)
        emit(.frame(try sample(0)))
        XCTAssertNil(model.observation)
        XCTAssertNil(model.selectedBox)
        XCTAssertFalse(model.frozen)
        XCTAssertTrue(model.active)
    }

    func testReplacedCaptureAndStoppedRequestCannotPublish() async throws {
        let model = MacWindowModel(), capture = WindowCapture()
        model.connect(capture)
        let emit = try XCTUnwrap(capture.receive)
        let old = source()
        emit(.sharing(source()))
        emit(.frame(try sample()))
        let box = Box(frame: CGRect(x: 20, y: 40, width: 120, height: 30), checked: true, canPress: true)
        model.inspectCheckboxes(trusted: true) { _, geometry in
            WindowInspection(source: old, geometry: geometry, boxes: [box])
        }
        try await waitForResult(model)
        XCTAssertFalse(model.inspectingCheckboxes)
        XCTAssertNil(model.observation)
        XCTAssertNotNil(model.issue)
        model.inspectCheckboxes(trusted: true) { WindowInspection(source: $0, geometry: $1, boxes: [box]) }
        model.stop()
        await Task.yield()
        model.selectCheckbox(box.id)
        XCTAssertNil(model.selectedBox)
        XCTAssertNil(model.observation)
        XCTAssertFalse(model.active)
    }

    func testLeavingTabClearsInspectionButKeepsPreview() throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        tabs.show(.app)
        let model = tabs.appWindow, capture = WindowCapture()
        model.connect(capture)
        capture.receive?(.sharing(source()))
        capture.receive?(.frame(try sample()))
        model.inspectCheckboxes(trusted: true) { _, _ in nil }
        XCTAssertTrue(model.inspectingCheckboxes)
        tabs.show(.changes)
        XCTAssertFalse(model.inspectingCheckboxes)
        XCTAssertTrue(model.active)
        XCTAssertFalse(model.frozen)
    }
}

extension WindowInspectionTests {
    /// Opt in with an isolated FilterDemo.app. No system picker or screen capture.
    func testNativeCheckboxReadback() async throws {
        try await checkFixture(duplicate: false)
    }

    func testNativeOverlappingWindowsAreRejected() async throws {
        try await checkFixture(duplicate: true)
    }

    private func checkFixture(duplicate: Bool) async throws {
        guard let executable = ProcessInfo.processInfo.environment["REXY_TEST_FILTER_DEMO"] else {
            throw XCTSkip("Set REXY_TEST_FILTER_DEMO to the FilterDemo executable.")
        }
        let log = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try Data().write(to: log)
        defer { try? FileManager.default.removeItem(at: log) }
        let output = try FileHandle(forWritingTo: log)
        defer { try? output.close() }
        let child = Process()
        child.executableURL = URL(fileURLWithPath: executable)
        if duplicate { child.arguments = ["--duplicate"] }
        child.standardOutput = output
        try child.run()
        defer { if child.isRunning { child.terminate() } }
        var line = ""
        for _ in 0..<100 {
            line = try String(contentsOf: log, encoding: .utf8)
            if line.contains("changes=0") || !child.isRunning { break }
            try await Task.sleep(for: .milliseconds(25))
        }
        let first = try XCTUnwrap(line.split(separator: "\n").first)
        let fields = first.dropFirst("window=".count).split(separator: " ").compactMap { Double($0) }
        guard fields.count == 5 else { return XCTFail("Missing fixture geometry") }
        let app = try XCTUnwrap(NSRunningApplication(processIdentifier: child.processIdentifier))
        let source = WindowSource(pid: child.processIdentifier, bundleID: try XCTUnwrap(app.bundleIdentifier),
                                  name: "Fixture", windowID: CGWindowID(fields[0]), process: app)
        let geometry = try XCTUnwrap(WindowGeometry(CGRect(x: fields[1], y: fields[2], width: fields[3], height: fields[4])))
        for _ in 0..<50 where !source.matchesCapture(geometry) {
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTAssertTrue(source.matchesCapture(geometry))
        let moved = try XCTUnwrap(WindowGeometry(geometry.screen.offsetBy(dx: 10, dy: 0)))
        XCTAssertFalse(source.matchesCapture(moved))
        try XCTSkipUnless(AXIsProcessTrusted(), "The test host needs Accessibility for this optional check.")
        let model = MacWindowModel(), capture = WindowCapture()
        model.connect(capture)
        defer { model.stop() }
        capture.receive?(.sharing(source))
        capture.receive?(.frame(WindowFrame(image: try sample().image, geometry: geometry, canMatchControls: true)))
        model.inspectCheckboxes()
        try await waitForResult(model)
        if duplicate {
            XCTAssertNil(model.observation)
            XCTAssertFalse(model.frozen)
            XCTAssertNotNil(model.issue)
            return
        }
        let inspection = try XCTUnwrap(model.observation, model.issue ?? "Missing checkbox observation")
        XCTAssertEqual(inspection.boxes.count, 1)
        let box = try XCTUnwrap(inspection.boxes.first)
        XCTAssertFalse(box.checked)
        XCTAssertTrue(box.canPress)
        model.selectCheckbox(box.id)
        XCTAssertEqual(model.selectedBox?.id, box.id)
        model.resume()
        XCTAssertNil(model.selectedBox)
        model.inspectCheckboxes()
        try await waitForResult(model)
        let again = try XCTUnwrap(model.observation?.boxes.first)
        XCTAssertNotEqual(again.id, box.id)
        XCTAssertFalse(again.checked)
        model.selectCheckbox(box.id)
        XCTAssertNil(model.selectedBox)
        let report = try String(contentsOf: log, encoding: .utf8)
        XCTAssertEqual(report.split(separator: "\n").dropFirst(), ["changes=0"])
    }
}
