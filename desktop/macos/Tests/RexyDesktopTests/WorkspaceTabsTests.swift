import AppKit
import RexyClient
import WebKit
import XCTest
@testable import RexyDesktop

final class WorkspaceTabsTests: XCTestCase {
    @MainActor
    func testTabsPreserveWebViewsAndClosingLastTabLeavesAWorkingBrowser() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        let first = tabs.active
        guard case .browser(let a) = first.content else { return XCTFail("Missing initial tab") }
        a.address = "http://localhost:5000"
        a.zoom = 125
        a.width = .phone
        tabs.newBrowser()
        let second = tabs.active
        guard case .browser(let b) = second.content else { return XCTFail("Missing second tab") }
        XCTAssertFalse(a.webView === b.webView)
        XCTAssertNotEqual(a.address, b.address)
        XCTAssertEqual(b.zoom, 100)
        XCTAssertEqual(b.width, .desktop)
        tabs.cycle(-1)
        XCTAssertEqual(tabs.active.id, first.id)
        XCTAssertEqual(a.zoom, 125)
        tabs.close(second)
        XCTAssertNil(b.webView.navigationDelegate)
        XCTAssertEqual(tabs.active.id, first.id)

        tabs.show(.changes)
        let count = tabs.items.count
        tabs.show(.changes)
        XCTAssertEqual(tabs.items.count, count)
        for tab in tabs.items { tabs.close(tab) }
        XCTAssertEqual(tabs.items.count, 1)
        guard case .browser = tabs.active.content else { return XCTFail("No replacement browser") }
        XCTAssertNotEqual(tabs.active.id, first.id)
    }

    @MainActor
    func testWebKitSelectionDoesNotClickAndStaleResultsCannotAttach() async throws {
        _ = NSApplication.shared
        let browser = BrowserModel(store: .nonPersistent())
        defer { browser.close() }
        let size = CGSize(width: 600, height: 400)
        browser.webView.frame = CGRect(origin: .zero, size: size)
        browser.webView.loadHTMLString("""
            <!doctype html><title>Fixture</title>
            <button style="position:absolute;left:20px;top:20px;width:120px;height:60px"
                    onclick="document.title='Clicked'">private label</button>
            """, baseURL: nil)
        try await waitFor { browser.pageLoaded || browser.issue != nil }
        XCTAssertNil(browser.issue)
        XCTAssertEqual(browser.title, "Fixture")

        browser.picking = true
        let point = CGPoint(x: 40, y: 40)
        let drag = CGSize(width: 16, height: 12)
        browser.pick(start: point, delta: drag, in: size) { _ in XCTFail("Move opened the editor") }
        try await waitFor { browser.history.current != nil || browser.issue != nil }
        let value = try XCTUnwrap(browser.history.current)
        XCTAssertEqual(value.tag, "button")
        XCTAssertFalse(value.summary.contains("private label"))
        XCTAssertEqual(value.offset, drag)
        XCTAssertEqual(browser.webView.title, "Fixture")

        browser.tool = .comment
        let surface = browser.surfaceID
        browser.pick(start: point, delta: .zero, in: size) { _ in XCTFail("Stale comment attached") }
        browser.zoom = 90
        XCTAssertNotEqual(browser.surfaceID, surface)
        browser.tool = .region
        var region: WebSelection?
        browser.pick(start: point, delta: drag, in: size) { region = $0 }
        try await waitFor { region != nil || browser.issue != nil }
        XCTAssertEqual(region?.isRegion, true)
        browser.webView(browser.webView, didStartProvisionalNavigation: nil)
        XCTAssertFalse(browser.picking)
        XCTAssertNil(browser.history.current)
        XCTAssertFalse(browser.history.canUndo)
    }

    @MainActor
    private func waitFor(_ condition: () -> Bool) async throws {
        let clock = ContinuousClock()
        let deadline = clock.now + .seconds(12)
        while !condition() {
            if clock.now >= deadline { throw ClientError("WebKit fixture timed out") }
            try await Task.sleep(for: .milliseconds(50))
        }
    }
}
