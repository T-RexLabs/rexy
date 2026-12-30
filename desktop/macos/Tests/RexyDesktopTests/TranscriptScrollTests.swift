import AppKit
import SwiftUI
import XCTest
import RexyClient
@testable import RexyDesktop

/// Opt in with REXY_SCROLL_BENCHMARK=1. Use the same build configuration,
/// server, display and window dimensions for comparisons on one Mac.
final class TranscriptScrollTests: XCTestCase {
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
        await client.close()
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
        """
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
