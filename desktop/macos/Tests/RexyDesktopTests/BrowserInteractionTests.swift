import AppKit
import RexyClient
import WebKit
import XCTest
@testable import RexyDesktop

@MainActor
final class BrowserInteractionTests: XCTestCase {
    let size = CGSize(width: 640, height: 480)

    private func waitFor(_ condition: () -> Bool) async throws {
        let clock = ContinuousClock()
        let deadline = clock.now + .seconds(6)
        while !condition() {
            if clock.now >= deadline { throw ClientError("Timed out waiting for the browser preview") }
            try await Task.sleep(for: .milliseconds(30))
        }
    }

    private func page(_ style: String = "") async throws -> BrowserModel {
        _ = NSApplication.shared
        let browser = BrowserModel(store: .nonPersistent())
        browser.webView.frame = CGRect(origin: .zero, size: size)
        browser.webView.loadHTMLString("""
            <!doctype html><style>
            body {margin:0; height:1500px} main {padding:40px}
            h2,p,section {width:100px;height:40px;margin:0}
            aside {position:fixed;top:230px}
            \(style)
            </style>
            <main><h2>Heading</h2><p>Body</p><section>Next</section><aside>Fixed</aside></main>
            """, baseURL: nil)
        try await waitFor { browser.pageLoaded }
        browser.picking = true
        browser.locate("select", value: "h2")
        try await waitFor { browser.history.current != nil }
        return browser
    }

    private func check(_ browser: BrowserModel, _ expected: [Int], axis: String = "top",
                       line: UInt = #line) async throws {
        let result = try await browser.webView.evaluateJavaScript("""
            Array.from(document.querySelector('main').children, n => Math.round(n.getBoundingClientRect().\(axis)))
            """)
        XCTAssertEqual(result as? [Int], expected, line: line)
    }

    func testVisitingAnotherNoteDoesNotDiscardGestureRedo() async throws {
        let browser = try await page()
        defer { browser.close() }
        let first = try XCTUnwrap(browser.history.current)
        browser.nudge(CGSize(width: 0, height: 25))
        let moved = try XCTUnwrap(browser.history.current)
        browser.locate("select", value: "p")
        try await waitFor { browser.history.current?.tag == "p" }
        let second = try XCTUnwrap(browser.history.current)
        browser.nudge(CGSize(width: 0, height: 18))
        browser.undo()
        XCTAssertTrue(browser.history.canRedo)
        browser.history.focus(first)
        XCTAssertEqual(browser.history.current, moved)
        XCTAssertTrue(browser.history.canRedo)
        browser.redo()
        XCTAssertEqual(browser.history.current?.webTargetID, second.webTargetID)
        XCTAssertEqual(browser.history.placements.count, 2)
    }

    func testStackPreviewMovesOnlyCollidingNeighborsAndCanBeToggled() async throws {
        let browser = try await page()
        defer { browser.close() }
        browser.nudge(CGSize(width: 0, height: 25))
        try await check(browser, [65,105,145,230])
        let target = try XCTUnwrap(browser.history.current)
        XCTAssertTrue(target.summary.contains("Make room"))
        XCTAssertFalse(target.summary.contains("Body"))
        let data = try JSONEncoder().encode(target)
        XCTAssertEqual(try JSONDecoder().decode(SurfaceSelection.self, from: data), target)
        browser.toggleSpacing()
        try await check(browser, [65,80,120,230])
        XCTAssertTrue(browser.history.current?.summary.contains("Move only") == true)
        browser.undo()
        try await check(browser, [65,105,145,230])
        browser.redo()
        try await check(browser, [65,80,120,230])
        browser.toggleSpacing()
        browser.picking = false
        try await check(browser, [40,80,120,230])
        let changed = try await browser.webView.evaluateJavaScript("document.querySelectorAll('[style]').length")
        XCTAssertEqual(changed as? Int, 0)
    }

    func testDragStartsAtTheVisiblePositionOfAShiftedSibling() async throws {
        let browser = try await page()
        defer { browser.close() }
        browser.nudge(CGSize(width: 0, height: 25))
        try await check(browser, [65,105,145,230])
        browser.pick(start: CGPoint(x: 70, y: 130), delta: CGSize(width: 0, height: 10),
                     in: size, comment: { _ in XCTFail() })
        try await waitFor { browser.history.current?.tag == "p" }
        try await check(browser, [65,115,155,230])
        XCTAssertEqual(browser.history.current?.sourceOffset.height, 35)
        browser.undo()
        try await check(browser, [65,105,145,230])
    }

    func testEditedTextKeepsItsPlaceWhenAnAdjacentHeadingMoves() async throws {
        let browser = try await page()
        defer { browser.close() }
        browser.locate("select", value: "p")
        try await waitFor { browser.history.current?.tag == "p" }
        let paragraph = try XCTUnwrap(browser.history.current)
        browser.history.record(paragraph.replacingText(with: "New"))
        browser.locate("select", value: "h2")
        try await waitFor { browser.history.current?.tag == "h2" }
        browser.nudge(CGSize(width: 0, height: 25))
        try await check(browser, [65,105,145,230])
        browser.locate("select", value: "p")
        try await waitFor { browser.history.current?.tag == "p" }
        browser.nudge(CGSize(width: 0, height: 5))
        try await check(browser, [65,110,150,230])
        XCTAssertEqual(browser.history.current?.replacementText, "New")
        browser.interact()
        browser.picking = false
        XCTAssertFalse(browser.interacting)
        try await check(browser, [40,80,120,230])
        let content = try await browser.webView.evaluateJavaScript("document.querySelector('p').textContent")
        XCTAssertEqual(content as? String, "Body")
    }

    func testRowAndUnsupportedLayouts() async throws {
        let browser = try await page("main{display:flex;gap:12px}")
        defer { browser.close() }
        browser.nudge(CGSize(width: 36, height: 0))
        try await check(browser, [76,184,292,40], axis: "left")
        browser.locate("select", value: "p")
        try await waitFor { browser.history.current?.tag == "p" }
        browser.nudge(CGSize(width: 60, height: 0))
        try await check(browser, [76,244,352,40], axis: "left")
        let grid = try await page("main{display:grid}")
        defer { grid.close() }
        grid.nudge(CGSize(width: 0, height: 25))
        try await check(grid, [65,80,120,230])
        XCTAssertNil(grid.history.current?.makesRoom)
    }

    func testInteractRemeasuresScrollAndDropsReplacedNodesWithoutRebinding() async throws {
        let browser = try await page()
        defer { browser.close() }
        browser.nudge(CGSize(width: 0, height: 20))
        let surface = browser.surfaceID
        let id = try XCTUnwrap(browser.history.current?.webTargetID)
        browser.interact()
        XCTAssertTrue(browser.interacting)
        XCTAssertFalse(browser.annotating)
        try await browser.webView.evaluateJavaScript("scrollTo(0,320)")
        browser.resumeAnnotations()
        try await waitFor { browser.annotating }
        XCTAssertEqual(surface, browser.surfaceID)
        XCTAssertNil(browser.history.current)
        XCTAssertEqual(browser.history.placements[id]?.sourceOffset.height, 20)
        var revealed = false
        browser.resumeAnnotations(reveal: id) { revealed = true }
        try await waitFor { revealed }
        XCTAssertEqual(browser.history.placements[id]?.sourceFrame.minY, 40)
        try await check(browser, [60,100,140,230])
        browser.locate("select", value: "p")
        try await waitFor { browser.history.current?.tag == "p" }
        browser.interact()
        try await browser.webView.evaluateJavaScript("const h=document.querySelector('h2');h.replaceWith(h.cloneNode(true))")
        browser.resumeAnnotations()
        try await waitFor { browser.annotating }
        XCTAssertNil(browser.history.placements[id])
        browser.undo()
        XCTAssertNil(browser.history.current)
        try await check(browser, [40,80,120,230])
    }
}
