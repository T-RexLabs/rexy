import AppKit
import SwiftUI
import XCTest
import RexyClient
@testable import RexyDesktop

/// Opt in with REXY_SCROLL_BENCHMARK=1. Use the same build configuration,
/// server, display and window dimensions for comparisons on one Mac.
final class TranscriptScrollTests: XCTestCase {
    @MainActor
    func testResponsiveTableOnlyScrollsWhenColumnsDoNotFit() {
        _ = NSApplication.shared
        checkTable(["Cedar", "North", "11", "-3"], overflowsWhenNarrow: false)
        checkTable(["North", "Rock and gravel", "3.2 km"], overflowsWhenNarrow: false)
        checkTable(["Northern lake circuit", "Exposed rock and gravel paths", "3.2 kilometres"], overflowsWhenNarrow: true)
    }

    @MainActor
    private func checkTable(_ values: [String], overflowsWhenNarrow: Bool) {
        let headers = values.count == 4 ? ["Route", "Region", "Cost", "Delta"] : ["Trail", "Surface", "Length"]
        let rows = [headers, values]
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 420, height: 240),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        let host = NSHostingView(rootView: ReplyTable(rows: rows, bodySize: 14) { Text(verbatim: $0) })
        window.contentView = host
        window.orderBack(nil)
        defer { window.orderOut(nil); window.contentView = nil }
        func hasOverflow(_ view: NSView) -> Bool {
            if let scroll = view as? NSScrollView, let document = scroll.documentView {
                return document.frame.width > scroll.contentView.bounds.width + 1
            }
            return view.subviews.contains(where: hasOverflow)
        }
        for (width, overflow) in [(420, false), (310, overflowsWhenNarrow), (520, false)] {
            window.setContentSize(NSSize(width: width, height: 240))
            window.layoutIfNeeded()
            window.displayIfNeeded()
            XCTAssertEqual(hasOverflow(host), overflow, "Table width \(width)")
        }
    }

    @MainActor
    func testScrollRichHistory() async throws {
        let env = ProcessInfo.processInfo.environment
        guard env["REXY_SCROLL_BENCHMARK"] == "1", let server = env["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_SCROLL_BENCHMARK and REXY_TEST_SERVER for native timing.")
        }
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let base = FileManager.default.temporaryDirectory.appendingPathComponent(suite)
        let project = base.appendingPathComponent("Sample", isDirectory: true)
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        defer {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: base)
        }
        let model = DesktopModel(server: URL(fileURLWithPath: server),
                                 sessionsDirectory: base.appendingPathComponent("state"), historyDefaults: defaults)
        model.openProject(project, offline: true)
        try await wait { !model.connecting }
        let client = try XCTUnwrap(model.workspace)
        let session = try XCTUnwrap(model.sessionID)
        let turns = env["REXY_SCROLL_LONG"] == "1" ? 48 : 16
        for turn in 1...turns {
            try await client.send(Prompt(Self.question(turn)), to: session)
            try await wait { model.transcript.messages.count == turn * 2 && !model.generating }
        }
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 468, height: 800),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        let start = CACurrentMediaTime()
        let host = NSHostingView(rootView: ConversationView(headerHeight: 52, headerInset: 0).environmentObject(model))
        window.contentView = host
        window.setContentSize(NSSize(width: 468, height: 800))
        window.orderBack(nil)
        defer { window.orderOut(nil); window.contentView = nil; model.tabs.shutDown() }
        window.layoutIfNeeded()
        window.displayIfNeeded()
        CATransaction.flush()
        print(String(format: "SCROLL first display=%.2f", (CACurrentMediaTime() - start) * 1000))
        try await Task.sleep(for: .milliseconds(500))
        let scroll = try XCTUnwrap(Self.transcript(host))
        let clip = scroll.contentView
        let document = try XCTUnwrap(scroll.documentView)
        XCTAssertGreaterThan(document.frame.height, 6000)
        print("SCROLL viewport=\(clip.bounds.size) height=\(document.frame.height)")
        // The entire fixture fits the retained window. Scrolling must not
        // change its height or move the requested position as rows load.
        let initialHeight = document.frame.height
        for pass in 1...3 {
            var maxDrift: CGFloat = 0
            var samples = [Double]()
            var positions = Set<Int>()
            for step in 0..<120 {
                let fraction = abs(Double(step - 60) / 60)
                let target = (document.frame.height - clip.bounds.height) * fraction
                let before = CACurrentMediaTime()
                clip.scroll(to: NSPoint(x: 0, y: target))
                scroll.reflectScrolledClipView(clip)
                window.layoutIfNeeded()
                window.displayIfNeeded()
                CATransaction.flush()
                await Task.yield()
                window.layoutIfNeeded()
                window.displayIfNeeded()
                CATransaction.flush()
                samples.append((CACurrentMediaTime() - before) * 1000)
                maxDrift = max(maxDrift, abs(clip.bounds.minY - target))
                positions.insert(Int(clip.bounds.minY))
                try await Task.sleep(for: .milliseconds(3))
            }
            XCTAssertGreaterThan(positions.count, 55)
            XCTAssertEqual(document.frame.height, initialHeight, accuracy: 1)
            XCTAssertLessThanOrEqual(maxDrift, 1, "The transcript moved away from the requested scroll position")
            samples.sort()
            print(String(format: "SCROLL pass=%d steps=%d median=%.2f p95=%.2f max=%.2f over16=%d",
                         pass, samples.count, samples[60], samples[113], samples[119], samples.filter { $0 > 16.67 }.count))
        }
        var typing = [Double]()
        for character in "Repeat the comparison" {
            let start = CACurrentMediaTime()
            model.draft.append(character)
            await Task.yield()
            window.layoutIfNeeded()
            window.displayIfNeeded()
            CATransaction.flush()
            typing.append((CACurrentMediaTime() - start) * 1000)
        }
        typing.sort()
        print(String(format: "DRAFT median=%.2f max=%.2f", typing[typing.count / 2], typing.last ?? 0))
        model.draft = ""
        let before = model.transcript.messages.map(\.sequence)
        model.startInCurrentProject()
        try await wait { !model.connecting && !model.loadingTranscript && model.sessionID != session }
        XCTAssertTrue(model.transcript.messages.isEmpty)
        let opening = CACurrentMediaTime()
        model.select(session)
        try await wait { !model.connecting && !model.loadingTranscript && model.sessionID == session }
        window.layoutIfNeeded()
        window.displayIfNeeded()
        CATransaction.flush()
        print(String(format: "REOPEN restored=%.2f", (CACurrentMediaTime() - opening) * 1000))
        XCTAssertEqual(model.transcript.messages.map(\.sequence), before)
        try await checkRestoredTranscript(host, height: initialHeight)
        XCTAssertTrue(model.prepareToQuit { _ in .alertFirstButtonReturn })
        window.contentView = nil
        await client.close()

        // Include server startup and replay with a fresh model and view.
        // AppKit itself and process-wide rendering caches are already warm.
        let launch = CACurrentMediaTime()
        let resumed = DesktopModel(server: URL(fileURLWithPath: server),
                                   sessionsDirectory: base.appendingPathComponent("state"), historyDefaults: defaults)
        let view = NSHostingView(rootView: ConversationView(headerHeight: 52, headerInset: 0).environmentObject(resumed))
        window.contentView = view
        resumed.resumeLastConversation()
        try await wait { !resumed.connecting && !resumed.loadingTranscript && resumed.sessionID == session }
        window.layoutIfNeeded()
        window.displayIfNeeded()
        CATransaction.flush()
        try await checkRestoredTranscript(view, height: initialHeight)
        print(String(format: "RESUME latest=%.2f", (CACurrentMediaTime() - launch) * 1000))
        XCTAssertEqual(resumed.transcript.messages.map(\.sequence), before)
        await resumed.workspace?.close()
    }

    @MainActor
    private func checkRestoredTranscript(_ host: NSView, height: CGFloat) async throws {
        let scroll = try XCTUnwrap(Self.transcript(host))
        try await wait {
            guard let content = scroll.documentView else { return false }
            return content.frame.height > 6000 && abs(content.frame.height - scroll.contentView.bounds.maxY) < 2
        }
        XCTAssertEqual(scroll.documentView?.frame.height ?? 0, height, accuracy: 1)
    }

    @MainActor
    private func wait(_ done: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(15)
        while !done() {
            if ContinuousClock.now > deadline { throw ClientError("Offline scroll fixture timed out") }
            try await Task.sleep(for: .milliseconds(25))
        }
    }

    @MainActor
    private static func transcript(_ view: NSView) -> NSScrollView? {
        if let scroll = view as? NSScrollView, scroll.bounds.height > 300 { return scroll }
        return view.subviews.lazy.compactMap { transcript($0) }.first
    }

    private static func question(_ turn: Int) -> String {
        if ProcessInfo.processInfo.environment["REXY_SCROLL_SECTIONS"] == "1" {
            return (1...4).map { part in
                "## Release \(turn) step \(part)\n\n" + String(repeating: "Check the notes before publishing. ", count: 8)
            }.joined(separator: "\n\n")
        }
        return """
        **Release \(turn)**

        | Page | Purpose | Runs |
        |---|---|---:|
        | [Learn Rust](https://rust-lang.org/learn) | Learn how to write Rust code. | 12 |
        | [Install Rust](https://rust-lang.org/tools/install) | Configure a development environment. | 2 |
        | Test | Validate changes. | \(turn) |

        ```mermaid
        flowchart TD
        A[Draft] --> B[Review]
        B -->|Ready| C[Publish]
        B -->|Changes| D[Revise]
        ```

        Review [the report](https://example.org/reports/\(turn)) with **the next steps** before publishing.
        """
    }
}
