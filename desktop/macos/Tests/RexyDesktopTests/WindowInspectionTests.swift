import AppKit
import os
import SwiftUI
import RexyClient
import XCTest
@testable import RexyDesktop

@MainActor
final class WindowInspectionTests: XCTestCase {
    private typealias Box = WindowInspection.Item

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
        for _ in 0..<500 where model.inspectingControls && model.observation == nil {
            try await Task.sleep(for: .milliseconds(5))
        }
    }

    func testOnlyMissingWindowMetadataCanRetry() {
        var readings: [Bool?] = [nil, true, false, true]
        XCTAssertTrue(WindowSource.verifyCapture { readings.removeFirst() })
        XCTAssertFalse(WindowSource.verifyCapture { readings.removeFirst() })
        XCTAssertEqual(readings, [true])
        XCTAssertFalse(WindowSource.verifyCapture { nil })
    }

    func testReplacementAndPositionLimits() {
        let field = Box(frame: .zero, state: .text, available: true)
        XCTAssertTrue(field.accepts(""))
        XCTAssertTrue(field.accepts(String(repeating: "å", count: 128)))
        XCTAssertFalse(field.accepts(String(repeating: "å", count: 129)))
        XCTAssertFalse(field.accepts("one\ntwo"))
        XCTAssertFalse(field.accepts("a\u{202e}b"))
        let bar = Box(frame: .zero, state: .scroll(0), available: true)
        for value in ["-1", "101", "01", "0.5", "50%", ""] {
            XCTAssertFalse(bar.accepts(value))
        }
        XCTAssertTrue(bar.accepts("0"))
        XCTAssertTrue(bar.accepts("100"))
    }

    func testAmbiguousAndOffscreenBoxesAreNotTargets() throws {
        let rect = CGRect(x: 10, y: 20, width: 100, height: 22)
        let boxes = [Box(frame: rect, state: .checkbox(false), available: true),
                     Box(frame: rect.offsetBy(dx: 2, dy: 2), state: .checkbox(true), available: true),
                     Box(frame: rect.offsetBy(dx: -20, dy: 0), state: .checkbox(false), available: false)]
        let result = WindowInspection(source: source(), geometry: try sample().geometry, items: boxes)
        XCTAssertTrue(result.items.isEmpty)
    }

    func testDryRunDoesNotStartAnnotationsAndExpiresOnMove() async throws {
        let model = MacWindowModel(), capture = WindowCapture()
        model.connect(capture)
        defer { model.stop() }
        let emit = try XCTUnwrap(capture.receive)
        emit(.sharing(source()))
        emit(.frame(try sample()))
        model.inspectControls(trusted: false) { _, _ in XCTFail("Untrusted"); return nil }
        XCTAssertTrue(model.needsAccessibility)
        XCTAssertTrue(model.active)
        XCTAssertFalse(model.frozen)
        let box = Box(frame: CGRect(x: 20, y: 40, width: 140, height: 24), state: .checkbox(false), available: true)
        model.inspectControls(trusted: true) { WindowInspection(source: $0, geometry: $1, items: [box]) }
        try await waitForResult(model)
        XCTAssertFalse(model.needsAccessibility)
        let result = try XCTUnwrap(model.observation)
        model.selectControl(box.id)
        XCTAssertEqual(model.selectedItems.first?.summary, "Checkbox · Off · Available")
        XCTAssertEqual(box.scaled(from: result.geometry.screen.size, to: CGSize(width: 300, height: 200)),
                       CGRect(x: 10, y: 20, width: 70, height: 12))
        model.annotate()
        XCTAssertFalse(model.picking)
        XCTAssertNil(model.controls)
        XCTAssertNil(model.history.current)
        emit(.frame(try sample(0)))
        XCTAssertNil(model.observation)
        XCTAssertNil(model.selectedItems.first)
        XCTAssertFalse(model.frozen)
        XCTAssertTrue(model.active)
    }

    func testUnsupportedWindowKeepsPreviewForAnnotation() async throws {
        let model = MacWindowModel(), capture = WindowCapture()
        model.connect(capture)
        capture.receive?(.sharing(source()))
        capture.receive?(.frame(try sample()))
        model.inspectControls(trusted: true) { WindowInspection(source: $0, geometry: $1, items: []) }
        try await waitForResult(model)
        XCTAssertTrue(model.issue?.contains("Annotate") == true)
        XCTAssertNotNil(model.frame)
        XCTAssertFalse(model.frozen)
        XCTAssertNil(model.observation)
        model.stop()
    }

    func testColdAccessibilityTreeRetriesOnlyTheInspection() async throws {
        let model = MacWindowModel(), capture = WindowCapture()
        model.connect(capture)
        defer { model.stop() }
        capture.receive?(.sharing(source()))
        capture.receive?(.frame(try sample()))
        let attempts = OSAllocatedUnfairLock(initialState: 0)
        let box = Box(frame: CGRect(x: 20, y: 40, width: 120, height: 24), state: .checkbox(true), available: true)
        model.inspectControls(trusted: true) { source, geometry in
            let count = attempts.withLock { $0 += 1; return $0 }
            guard count > 1 else { return nil }
            return WindowInspection(source: source, geometry: geometry, items: [box])
        }
        try await waitForResult(model)
        XCTAssertEqual(model.observation?.items.first?.id, box.id)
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
        let box = Box(frame: CGRect(x: 20, y: 40, width: 120, height: 24), state: .checkbox(true), available: true)
        model.inspectControls(trusted: true) { WindowInspection(source: $0, geometry: $1, items: [box]) }
        try await waitForResult(model)
        model.selectControl(box.id)
        let request = WindowControlRequest(workspace: workspace, session: "test", prompt: try Prompt("Turn it off"),
                                      items: [box], surface: model.surfaceID)
        model.begin(request)
        let message = request.prompt.id
        let page = try JSONDecoder().decode(EventPage.self, from: Data("""
        {"through":3,"more":false,"events":[{"sequence":1,"kind":"assistant","text":"Earlier message"},
        {"sequence":2,"kind":"user","messageId":"\(message)"}],
        "windowPlan":{"message":"\(message)","action":"test-action","steps":[{"target":1,"value":"off"}]}}
        """.utf8))
        model.receiveControl(page, session: "other")
        XCTAssertNil(request.proposal)
        model.receiveControl(page, session: "test")
        XCTAssertEqual(request.proposal?.steps.first?.value, "off")
        model.stop()
        model.receiveControl(page, session: "test")
        model.approveControls()
        XCTAssertNil(model.control)
        XCTAssertNil(model.selectedItems.first)
        XCTAssertNil(request.task)
        XCTAssertFalse(request.running)
        await workspace.close()
    }

    func testReplacedCaptureAndStoppedRequestCannotPublish() async throws {
        let model = MacWindowModel(), capture = WindowCapture()
        model.connect(capture)
        let emit = try XCTUnwrap(capture.receive)
        let old = source()
        emit(.sharing(source()))
        emit(.frame(try sample()))
        let box = Box(frame: CGRect(x: 20, y: 40, width: 120, height: 30), state: .checkbox(true), available: true)
        model.inspectControls(trusted: true) { _, geometry in
            WindowInspection(source: old, geometry: geometry, items: [box])
        }
        try await waitForResult(model)
        XCTAssertFalse(model.inspectingControls)
        XCTAssertNil(model.observation)
        XCTAssertTrue(model.issue?.contains("Annotate") == true)
        model.inspectControls(trusted: true) { WindowInspection(source: $0, geometry: $1, items: [box]) }
        model.stop()
        await Task.yield()
        model.selectControl(box.id)
        XCTAssertNil(model.selectedItems.first)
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
        model.inspectControls(trusted: true) { _, _ in nil }
        XCTAssertTrue(model.inspectingControls)
        tabs.show(.changes)
        XCTAssertFalse(model.inspectingControls)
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

    func testLiveDesktopControls() async throws {
        guard ProcessInfo.processInfo.environment["REXY_LIVE_CONTROLS"] == "1" else {
            throw XCTSkip("Set REXY_LIVE_CONTROLS=1 to use the signed-in ChatGPT provider.")
        }
        try await checkFixture(duplicate: false, live: true, controls: true)
    }

    func testNativeEditingAndScrolling() async throws {
        try await checkFixture(duplicate: false, controls: true)
    }

    private func checkFixture(duplicate: Bool, live: Bool = false, controls: Bool = false) async throws {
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
        if controls { child.arguments = ["--controls", "--intervene"] }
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
            try await exerciseDesktop(source, geometry, log, controls: controls)
            return
        }
        let model = MacWindowModel(), capture = WindowCapture()
        model.connect(capture)
        defer { model.stop() }
        capture.receive?(.sharing(source))
        capture.receive?(.frame(WindowFrame(image: try sample().image, geometry: geometry, canMatchControls: true)))
        model.inspectControls()
        try await waitForResult(model)
        if duplicate {
            XCTAssertNil(model.observation)
            XCTAssertFalse(model.frozen)
            XCTAssertNotNil(model.issue)
            return
        }
        let inspection = try XCTUnwrap(model.observation, model.issue ?? "Missing checkbox observation")
        if controls {
            XCTAssertEqual(inspection.items.filter { $0.role == .text }.count, 1)
            let field = try XCTUnwrap(inspection.items.first { $0.role == .text })
            let bar = try XCTUnwrap(inspection.items.first { $0.role == .scroll })
            let original = await MacControl.fingerprint(field)
            let limit = ContinuousClock.now.advanced(by: .seconds(10))
            let edit = await MacControl.apply(field, value: "Cedar", originalText: original,
                                              source: source, geometry: geometry, until: limit)
            XCTAssertEqual(edit, .verified)
            let stale = await MacControl.apply(field, value: "Overwrite", originalText: original,
                                               source: source, geometry: geometry, until: limit)
            XCTAssertEqual(stale, .stale)
            let scroll = await MacControl.apply(bar, value: "100", originalText: nil,
                                                source: source, geometry: geometry, until: limit)
            XCTAssertEqual(scroll, .verified)
            try await Task.sleep(for: .milliseconds(300))
            let changes = try String(contentsOf: log, encoding: .utf8)
            XCTAssertTrue(changes.contains("edited=Cedar") && changes.contains("scroll=bottom"), changes)
            XCTAssertFalse(changes.contains("edited=other"))
            return
        }
        XCTAssertEqual(inspection.items.count, 1)
        let box = try XCTUnwrap(inspection.items.first)
        XCTAssertEqual(box.state, .checkbox(false))
        XCTAssertTrue(box.available)
        model.selectControl(box.id)
        XCTAssertEqual(model.selectedItems.first?.id, box.id)
        model.resume()
        XCTAssertNil(model.selectedItems.first)
        model.inspectControls()
        try await waitForResult(model)
        let again = try XCTUnwrap(model.observation?.items.first)
        XCTAssertNotEqual(again.id, box.id)
        XCTAssertEqual(again.state, .checkbox(false))
        model.selectControl(box.id)
        XCTAssertNil(model.selectedItems.first)
        let report = try String(contentsOf: log, encoding: .utf8)
        XCTAssertEqual(report.split(separator: "\n").dropFirst(), ["changes=0"])
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        let expired = await MacControl.apply(again, value: "on", originalText: nil, source: source, geometry: geometry, until: .now)
        XCTAssertEqual(expired, .stale)
        let stale = await MacControl.apply(again, value: "on", originalText: nil, source: source, geometry: moved, until: deadline)
        XCTAssertEqual(stale, .stale)
        let noChange = await MacControl.apply(again, value: "off", originalText: nil, source: source, geometry: geometry, until: deadline)
        XCTAssertEqual(noChange, .verified)
        let result = await MacControl.apply(again, value: "on", originalText: nil, source: source, geometry: geometry, until: deadline)
        XCTAssertEqual(result, .verified)
        let replay = await MacControl.apply(again, value: "off", originalText: nil, source: source, geometry: geometry, until: deadline)
        XCTAssertEqual(replay, .stale)
        XCTAssertEqual(try String(contentsOf: log, encoding: .utf8).split(separator: "\n").dropFirst(),
                       ["changes=0", "Oak, Spruce · Changes 1", "changes=1"])
    }
}

extension WindowInspectionTests {
    private func exerciseDesktop(_ source: WindowSource, _ geometry: WindowGeometry, _ log: URL, controls: Bool) async throws {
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
        if controls {
            let frame = try XCTUnwrap(NSImage(data: Data(contentsOf: log.appendingPathExtension("png")))?
                .cgImage(forProposedRect: nil, context: nil, hints: nil))
            capture.receive?(.frame(WindowFrame(image: frame, geometry: geometry, canMatchControls: true)))
            let preview = Task {
                var last: Data?
                while !Task.isCancelled {
                    let data = try Data(contentsOf: log.appendingPathExtension("png"))
                    if last != data, let image = NSImage(data: data)?.cgImage(forProposedRect: nil, context: nil, hints: nil) {
                        capture.receive?(.frame(WindowFrame(image: image, geometry: geometry, canMatchControls: true)))
                        last = data
                    }
                    try await Task.sleep(for: .milliseconds(100))
                }
            }
            defer { preview.cancel() }
            try await exercisePlan(desktop, log, host)
            try await exerciseRecovery(desktop, log)
            await server.close()
            return
        }
        for allow in [true, false] {
            let frame = try XCTUnwrap(NSImage(data: Data(contentsOf: log.appendingPathExtension("png")))?
                .cgImage(forProposedRect: nil, context: nil, hints: nil))
            capture.receive?(.frame(WindowFrame(image: frame, geometry: geometry, canMatchControls: true)))
            model.inspectControls()
            try await waitForResult(model)
            let box = try XCTUnwrap(model.observation?.items.first, model.issue ?? "Cannot inspect")
            XCTAssertEqual(box.state, .checkbox(!allow))
            model.selectControl(box.id)
            let before = try String(contentsOf: log, encoding: .utf8)
            let count = desktop.transcript.messages.count
            XCTAssertTrue(desktop.canRequestControls)
            desktop.requestControls(allow ? "Turn this checkbox on and verify its state." : "Turn this checkbox off.")
            try await waitUntil { model.control?.proposal != nil || model.control == nil }
            let proposal = try XCTUnwrap(model.control?.proposal, model.issue ?? desktop.error ??
                desktop.transcript.messages.last?.text ?? desktop.transcript.messages.last?.reason ?? "Missing action")
            guard proposal.steps.first?.value == (allow ? "on" : "off") else { return XCTFail("Unexpected proposal") }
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
                model.approveControls()
                model.approveControls()
            } else {
                desktop.tabs.show(.changes)
                model.approveControls()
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

    private func exercisePlan(_ desktop: DesktopModel, _ log: URL, _ host: NSView) async throws {
        func changes() throws -> String { try String(contentsOf: log, encoding: .utf8) }
        func proof(_ name: String) throws {
            guard let folder = ProcessInfo.processInfo.environment["REXY_CHECKBOX_PROOF"] else { return }
            host.window?.layoutIfNeeded()
            host.window?.displayIfNeeded()
            let rep = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
            host.cacheDisplay(in: host.bounds, to: rep)
            let file = URL(fileURLWithPath: folder).appendingPathComponent(name + ".png")
            try rep.representation(using: .png, properties: [:])?.write(to: file)
        }
        let model = desktop.tabs.appWindow
        model.inspectControls()
        try await waitForResult(model)
        let items = try XCTUnwrap(model.observation?.items, model.issue ?? "Cannot inspect")
        model.selectControl(try XCTUnwrap(items.first { $0.role == .text }).id)
        model.selectControl(try XCTUnwrap(items.first { $0.role == .scroll }).id)
        let before = try changes()
        XCTAssertTrue(desktop.canRequestControls)
        desktop.requestControls("First replace the text in field 1 with Cedar. Then scroll target 2 to the bottom (100%). Verify both.")
        try await waitUntil { model.control?.proposal != nil || model.control == nil }
        let request = try XCTUnwrap(model.control, model.issue ?? desktop.error ??
            desktop.transcript.messages.last?.text ?? "Missing request")
        let plan = try XCTUnwrap(request.proposal)
        guard plan.steps.map(\.target) == [1, 2], plan.steps.map(\.value) == ["Cedar", "100"] else {
            return XCTFail("Unexpected proposal")
        }
        XCTAssertEqual(try changes(), before)
        try await Task.sleep(for: .milliseconds(300))
        try proof("review")
        model.approveControls()
        try await waitUntil { request.completed == 1 || model.control == nil }
        XCTAssertEqual(request.completed, 1, model.issue ?? "No first step")
        model.pauseControl()
        try await Task.sleep(for: .seconds(2))
        XCTAssertTrue(request.paused)
        XCTAssertEqual(desktop.status(try XCTUnwrap(desktop.activeChat)), .paused)
        XCTAssertTrue(try changes().contains("edited=Cedar"))
        XCTAssertFalse(try changes().contains("scroll="))
        try proof("paused")
        model.approveControls()
        try await waitUntil { model.control == nil && !desktop.generating && desktop.transcript.messages.last?.kind == "assistant" }
        XCTAssertNil(model.issue)
        XCTAssertEqual(request.completed, 2)
        XCTAssertEqual(try changes().components(separatedBy: "edited=").count, 2)
        XCTAssertTrue(try changes().contains("scroll=bottom"))
        XCTAssertEqual(desktop.draft, "Unsent draft")
        XCTAssertFalse(desktop.transcript.messages.contains { message in
            ["Fixture only", "Initial fixture", "Unsent draft", "data:image/"].contains {
                message.text?.contains($0) == true
            }
        })
        print("Live controls", desktop.catalog?.choices.current ?? "", try XCTUnwrap(desktop.transcript.messages.last?.text))
    }

    private func exerciseRecovery(_ desktop: DesktopModel, _ log: URL) async throws {
        let model = desktop.tabs.appWindow
        func propose(_ roles: [ControlRole], _ text: String) async throws -> WindowControlRequest {
            model.inspectControls()
            try await waitForResult(model)
            for role in roles {
                model.selectControl(try XCTUnwrap(model.observation?.items.first { $0.role == role }).id)
            }
            desktop.requestControls(text)
            try await waitUntil { model.control?.proposal != nil || model.control == nil }
            return try XCTUnwrap(model.control, model.issue ?? desktop.transcript.messages.last?.text ?? "Missing request")
        }
        let request = try await propose([.checkbox, .text], "First turn checkbox 1 on. Then replace field 2 with Pine.")
        guard request.proposal?.steps.map(\.value) == ["on", "Pine"],
              request.proposal?.steps.map(\.target) == [1, 2] else { return XCTFail("Unexpected proposal") }
        model.approveControls()
        try await waitUntil { request.completed == 1 || model.control == nil }
        model.pauseControl()
        try await Task.sleep(for: .seconds(2))
        let paused = try String(contentsOf: log, encoding: .utf8)
        XCTAssertTrue(paused.hasSuffix("edited=other\n"))
        model.approveControls()
        try await waitUntil { model.control == nil && !desktop.generating }
        XCTAssertEqual(request.completed, 1)
        XCTAssertTrue(model.issue?.contains("Target changed") == true, model.issue ?? "")
        XCTAssertEqual(try String(contentsOf: log, encoding: .utf8), paused)
        print("Live interrupted", desktop.transcript.messages.last?.text ?? "")
        let recovery = try await propose([.text], "Replace the newly selected field 1 with Cedar.")
        guard recovery.proposal?.steps.map(\.value) == ["Cedar"] else { return XCTFail("Unexpected proposal") }
        model.approveControls()
        try await waitUntil { model.control == nil && !desktop.generating }
        XCTAssertEqual(recovery.completed, 1)
        XCTAssertEqual(try String(contentsOf: log, encoding: .utf8), paused + "edited=Cedar\n")
        XCTAssertFalse(desktop.transcript.messages.contains { $0.text?.contains("Manual edit") == true })
        print("Live recovered", desktop.transcript.messages.last?.text ?? "")
    }

    private func waitUntil(_ done: () -> Bool) async throws {
        for _ in 0..<1300 {
            if done() { return }
            try await Task.sleep(for: .milliseconds(50))
        }
        throw ClientError("Desktop did not reach the expected control state.")
    }
}
