import SwiftUI
import XCTest
@testable import RexyDesktop

final class LibraryScrollTests: XCTestCase {
    @MainActor
    func testLibraryScrolling() async throws {
        let env = ProcessInfo.processInfo.environment
        guard env["REXY_LIBRARY_BENCHMARK"] == "1" else {
            throw XCTSkip("Set REXY_LIBRARY_BENCHMARK for native Library timing.")
        }
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(suite)
        defer {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: directory)
        }
        let model = DesktopModel(sessionsDirectory: directory, historyDefaults: defaults)
        let store = try model.libraryStore()
        var base = KnowledgeCollection(name: "Field guide")
        let count = env["REXY_LIBRARY_LARGE"] == "1" ? 1_000 : 120
        var root: UUID?
        for index in 0..<count {
            var item = try store.save(.note("Route \(index)", text: "Trail notes \(index)"), image: nil)
            if index == 0 { root = item.page?.id }
            if index == 1, var page = item.page {
                page.parent = root
                item = try store.update(item, title: item.name, text: item.text, properties: page)
            }
            base.set(item, included: true)
        }
        try store.writeCollections([base])
        let location = model.libraryLocation
        location.open(.bases, base: base.id)
        let grid = env["REXY_LIBRARY_GRID"] == "1"
        defaults.set(grid, forKey: "desktop.libraryCards")
        let host = NSHostingView(rootView: LibraryWorkspace(location: location, headerHeight: 52, inset: 0)
            .environmentObject(model).defaultAppStorage(defaults))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1060, height: 800),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        window.contentView = host
        window.orderBack(nil)
        defer { window.orderOut(nil); window.contentView = nil; model.tabs.shutDown() }
        func catalog(_ view: NSView) -> NSScrollView? {
            if let scroll = view as? LibraryScrollView, scroll.bounds.height > 300 { return scroll }
            for child in view.subviews {
                if let found = catalog(child) { return found }
            }
            return nil
        }
        func display() {
            window.layoutIfNeeded()
            window.displayIfNeeded()
            CATransaction.flush()
        }
        for _ in 0..<100 {
            display()
            if catalog(host)?.documentView?.frame.height ?? 0 > 2500 { break }
            try await Task.sleep(for: .milliseconds(50))
        }
        let scroll = try XCTUnwrap(catalog(host))
        // The inline outline yields its width to the catalog in compact windows.
        let wide = scroll.bounds.width
        XCTAssertLessThan(wide, 840)
        window.setContentSize(NSSize(width: 920, height: 800))
        try await Task.sleep(for: .milliseconds(150))
        display()
        XCTAssertGreaterThan(scroll.bounds.width, wide)
        window.setContentSize(NSSize(width: 1060, height: 800))
        try await Task.sleep(for: .milliseconds(150))
        display()
        XCTAssertEqual(scroll.bounds.width, wide, accuracy: 1)
        let clip = scroll.contentView
        let document = try XCTUnwrap(scroll.documentView)
        XCTAssertGreaterThan(document.frame.height, 2500)
        let capacity = document.subviews.count
        XCTAssertLessThan(capacity, base.members.count)
        for pass in 1...2 {
            var samples = [Double]()
            var positions = Set<Int>()
            for step in 0..<120 {
                let fraction = 1 - abs(Double(step - 60) / 60)
                let target = (document.frame.height - clip.bounds.height) * fraction
                let before = CACurrentMediaTime()
                clip.scroll(to: NSPoint(x: 0, y: target))
                scroll.reflectScrolledClipView(clip)
                display()
                await Task.yield()
                display()
                samples.append((CACurrentMediaTime() - before) * 1000)
                positions.insert(Int(clip.bounds.minY))
                try await Task.sleep(for: .milliseconds(3))
            }
            XCTAssertGreaterThan(positions.count, 55)
            XCTAssertEqual(document.subviews.count, capacity)
            samples.sort()
            print(String(format: "LIBRARY grid=%d pass=%d height=%.0f median=%.2f p95=%.2f max=%.2f over33=%d",
                         grid ? 1 : 0, pass, document.frame.height, samples[60], samples[113], samples[119],
                         samples.filter { $0 > 33.33 }.count))
        }
        let middle = (document.frame.height - clip.bounds.height) * 0.6
        clip.scroll(to: NSPoint(x: 0, y: middle))
        scroll.reflectScrolledClipView(clip)
        display()
        try await Task.sleep(for: .milliseconds(150))
        let anchor = try XCTUnwrap(location.position.anchor)
        let cell = try XCTUnwrap(document.subviews.first { $0.frame.intersects(clip.bounds) })
        let button = try XCTUnwrap(cell.subviews.compactMap { $0 as? NSButton }.first)
        button.performClick(nil)
        XCTAssertNotNil(location.document)
        try await Task.sleep(for: .milliseconds(150))
        display()
        location.back()
        try await Task.sleep(for: .milliseconds(150))
        display()
        let restored = try XCTUnwrap(catalog(host))
        XCTAssertEqual(location.position.anchor, anchor)
        XCTAssertEqual(restored.contentView.bounds.minY, middle, accuracy: 1)
    }
}
