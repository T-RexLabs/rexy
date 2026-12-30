import AppKit
import os
import SwiftUI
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
        XCTAssertEqual(model.selectedBox?.summary, "Checkbox · Off · Available")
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

    func testColdAccessibilityTreeRetriesOnlyTheInspection() async throws {
        let model = MacWindowModel(), capture = WindowCapture()
        model.connect(capture)
        defer { model.stop() }
        capture.receive?(.sharing(source()))
        capture.receive?(.frame(try sample()))
        let attempts = OSAllocatedUnfairLock(initialState: 0)
        let box = Box(frame: CGRect(x: 20, y: 40, width: 120, height: 24), checked: true, canPress: true)
        model.inspectCheckboxes(trusted: true) { source, geometry in
            let count = attempts.withLock { $0 += 1; return $0 }
            guard count > 1 else { return nil }
            return WindowInspection(source: source, geometry: geometry, boxes: [box])
        }
        try await waitForResult(model)
        XCTAssertEqual(model.observation?.boxes.first?.id, box.id)
        XCTAssertEqual(attempts.withLock { $0 }, 2)
        XCTAssertNil(model.control)
    }

    func testStopImmediatelyRevokesAPendingRequest() async throws {
        guard let server = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER for a private workspace connection.")
        }
        let base = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let folder = base.appendingPathComponent("Sample")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: base) }
        let workspace = try await Workspace.connect(binary: URL(fileURLWithPath: server), root: folder,
                                                    state: base.appendingPathComponent("Sessions"), offline: true)
        let model = MacWindowModel(), capture = WindowCapture()
        model.connect(capture)
        capture.receive?(.sharing(source()))
        capture.receive?(.frame(try sample()))
        let box = Box(frame: CGRect(x: 20, y: 40, width: 120, height: 24), checked: true, canPress: true)
        model.inspectCheckboxes(trusted: true) { WindowInspection(source: $0, geometry: $1, boxes: [box]) }
        try await waitForResult(model)
        model.selectCheckbox(box.id)
        let request = CheckboxRequest(workspace: workspace, session: "test", prompt: try Prompt("Turn it off"),
                                      box: box, surface: model.surfaceID)
        model.begin(request)
        let message = request.prompt.id
        let page = try JSONDecoder().decode(EventPage.self, from: Data("""
        {"through":3,"more":false,"events":[{"sequence":1,"kind":"assistant","text":"Earlier message"},
        {"sequence":2,"kind":"user","messageId":"\(message)"}],
        "checkbox":{"message":"\(message)","action":"test-action","checked":false}}
        """.utf8))
        model.receiveControl(page, session: "other")
        XCTAssertNil(request.proposal)
        model.receiveControl(page, session: "test")
        XCTAssertEqual(request.proposal?.checked, false)
        model.stop()
        model.receiveControl(page, session: "test")
        model.approveCheckbox()
        XCTAssertNil(model.control)
        XCTAssertNil(model.selectedBox)
        XCTAssertNil(request.task)
        XCTAssertFalse(request.executing)
        await workspace.close()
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

    func testLiveDesktopCheckbox() async throws {
        guard ProcessInfo.processInfo.environment["REXY_LIVE_CHECKBOX"] == "1" else {
            throw XCTSkip("Set REXY_LIVE_CHECKBOX=1 to use the signed-in ChatGPT provider.")
        }
        try await checkFixture(duplicate: false, live: true)
    }

    private func checkFixture(duplicate: Bool, live: Bool = false) async throws {
        guard let executable = ProcessInfo.processInfo.environment["REXY_TEST_FILTER_DEMO"] else {
            throw XCTSkip("Set REXY_TEST_FILTER_DEMO to the FilterDemo executable.")
        }
        let log = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let preview = log.appendingPathExtension("png")
        try Data().write(to: log)
        defer {
            try? FileManager.default.removeItem(at: log)
            try? FileManager.default.removeItem(at: preview)
        }
        let output = try FileHandle(forWritingTo: log)
        defer { try? output.close() }
        let child = Process()
        child.executableURL = URL(fileURLWithPath: executable)
        if duplicate { child.arguments = ["--duplicate"] }
        if live { child.environment = ["REXY_FILTER_PREVIEW": preview.path] }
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
        if live {
            try await exerciseDesktop(source, geometry, log)
            return
        }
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
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        let expired = await MacControl.setCheckbox(again, checked: true, source: source, geometry: geometry, until: .now)
        XCTAssertEqual(expired, .stale)
        let stale = await MacControl.setCheckbox(again, checked: true, source: source, geometry: moved, until: deadline)
        XCTAssertEqual(stale, .stale)
        let noChange = await MacControl.setCheckbox(again, checked: false, source: source, geometry: geometry, until: deadline)
        XCTAssertEqual(noChange, .off)
        let result = await MacControl.setCheckbox(again, checked: true, source: source, geometry: geometry, until: deadline)
        XCTAssertEqual(result, .on)
        let replay = await MacControl.setCheckbox(again, checked: false, source: source, geometry: geometry, until: deadline)
        XCTAssertEqual(replay, .stale)
        XCTAssertEqual(try String(contentsOf: log, encoding: .utf8).split(separator: "\n").dropFirst(),
                       ["changes=0", "Oak, Spruce · Changes 1", "changes=1"])
    }
}

extension WindowInspectionTests {
    private func exerciseDesktop(_ source: WindowSource, _ geometry: WindowGeometry, _ log: URL) async throws {
        _ = NSApplication.shared
        let env = ProcessInfo.processInfo.environment
        let binary = URL(fileURLWithPath: try XCTUnwrap(env["REXY_TEST_SERVER"]))
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let base = FileManager.default.temporaryDirectory.appendingPathComponent(suite)
        defer {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: base)
        }
        let desktop = DesktopModel(server: binary, sessionsDirectory: base.appendingPathComponent("Sessions"),
                                   historyDefaults: defaults)
        let profile = try ProviderProfile(provider: .chatgpt,
            config: DesktopModel.support().appendingPathComponent("Providers/chatgpt"))
        let project = env["REXY_CHECKBOX_PROJECT"] == "1"
        let folder = try project ? base.appendingPathComponent("Sample") : XCTUnwrap(desktop.chatsURL)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        desktop.openProject(folder, offline: false,
                            setup: .init(profile: profile, selected: "", models: []))
        try await waitUntil { !desktop.connecting }
        let server = try XCTUnwrap(desktop.workspace, desktop.error ?? "Connection failed")
        XCTAssertEqual(desktop.hasProject, project)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1160, height: 740),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        let host = NSHostingView(rootView: WorkspaceWindow().environmentObject(desktop))
        window.contentView = host
        window.setContentSize(NSSize(width: 1160, height: 740))
        window.orderBack(nil)
        defer { window.orderOut(nil); window.contentView = nil; desktop.tabs.shutDown() }
        desktop.tabs.show(.app)
        desktop.layout = .split
        let model = desktop.tabs.appWindow, capture = WindowCapture()
        model.connect(capture)
        capture.receive?(.sharing(source))
        desktop.draft = "Unsent draft"
        for allow in [true, false] {
            let frame = try XCTUnwrap(NSImage(data: Data(contentsOf: log.appendingPathExtension("png")))?
                .cgImage(forProposedRect: nil, context: nil, hints: nil))
            capture.receive?(.frame(WindowFrame(image: frame, geometry: geometry, canMatchControls: true)))
            model.inspectCheckboxes()
            try await waitForResult(model)
            let box = try XCTUnwrap(model.observation?.boxes.first, model.issue ?? "Cannot inspect")
            XCTAssertEqual(box.checked, !allow)
            model.selectCheckbox(box.id)
            let before = try String(contentsOf: log, encoding: .utf8)
            let count = desktop.transcript.messages.count
            XCTAssertTrue(desktop.canRequestCheckbox)
            desktop.requestCheckbox(allow ? "Turn this checkbox on and verify its state." : "Turn this checkbox off.")
            try await waitUntil { model.control?.proposal != nil || model.control == nil }
            let proposal = try XCTUnwrap(model.control?.proposal, model.issue ?? desktop.error ??
                desktop.transcript.messages.last?.text ?? desktop.transcript.messages.last?.reason ?? "Missing action")
            guard proposal.checked == allow else { return XCTFail("Unexpected proposal") }
            XCTAssertEqual(try String(contentsOf: log, encoding: .utf8), before)
            try await Task.sleep(for: .milliseconds(300))
            window.layoutIfNeeded()
            window.displayIfNeeded()
            if let folder = env["REXY_CHECKBOX_PROOF"], let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds) {
                host.cacheDisplay(in: host.bounds, to: rep)
                let file = URL(fileURLWithPath: folder).appendingPathComponent(allow ? "approve.png" : "cancel.png")
                try rep.representation(using: .png, properties: [:])?.write(to: file)
            }
            if allow {
                model.approveCheckbox()
                model.approveCheckbox()
            } else {
                desktop.tabs.show(.changes)
                model.approveCheckbox()
                XCTAssertNil(model.control)
            }
            try await waitUntil {
                desktop.transcript.messages.count > count && desktop.transcript.messages.last?.kind == "assistant"
                    && !desktop.generating
            }
            XCTAssertNil(model.issue)
            XCTAssertEqual(desktop.draft, "Unsent draft")
            XCTAssertFalse(desktop.transcript.messages.contains { message in
                ["Fixture only", "Unsent draft", "Available only", "local.rexy-evaluation", "data:image/"].contains {
                    message.text?.contains($0) == true
                }
            })
            let reply = try XCTUnwrap(desktop.transcript.messages.last?.text)
            print("Live checkbox", desktop.catalog?.choices.current ?? "", allow, reply)
            XCTAssertFalse(reply.contains("Fixture only"))
            XCTAssertEqual(try String(contentsOf: log, encoding: .utf8).split(separator: "\n").dropFirst(),
                           ["changes=0", "Oak, Spruce · Changes 1", "changes=1"])
        }
        await server.close()
    }

    private func waitUntil(_ done: () -> Bool) async throws {
        for _ in 0..<1300 {
            if done() { return }
            try await Task.sleep(for: .milliseconds(50))
        }
        throw ClientError("Desktop did not reach the expected control state.")
    }
}
