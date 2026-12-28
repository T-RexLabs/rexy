import AppKit
import RexyClient
import WebKit
import XCTest
@testable import RexyDesktop

final class WorkspaceTabsTests: XCTestCase {
    func testDefaultAndConstrainedColumnWidths() {
        let standard = WorkspaceColumns(width: 1440, showsSidebar: true, split: true, sidebarWidth: nil, chatWidth: nil)
        XCTAssertEqual(standard.sidebar, 259)
        XCTAssertEqual(standard.chat, 461)
        let minimum = WorkspaceColumns(width: 970, showsSidebar: true, split: true, sidebarWidth: 310, chatWidth: 700)
        XCTAssertEqual(minimum.chat, 320)
        XCTAssertEqual(970 - minimum.sidebar - minimum.chat - 2, 415)
        let hidden = WorkspaceColumns(width: 970, showsSidebar: false, split: false, sidebarWidth: 200, chatWidth: 400)
        XCTAssertEqual(hidden.chat, 970)
    }

    @MainActor
    func testClosingTabsOnTheRightReleasesCaptureAndSelectsSurvivor() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        let first = tabs.active
        tabs.show(.app)
        let stream = WindowCapture()
        tabs.appWindow.connect(stream)
        tabs.closeToRight(of: first)
        XCTAssertNil(stream.receive)
        XCTAssertEqual(tabs.items.count, 1)
        XCTAssertEqual(tabs.active.id, first.id)
    }

    @MainActor
    func testReviewNotesLeavesAnyOpenPatchAndRevealsWorkspace() async {
        _ = NSApplication.shared
        let model = DesktopModel()
        model.tabs.patch = URL(fileURLWithPath: "/sample.patch")
        model.layout = .chat
        model.review.section = .edits
        model.showNotes()
        XCTAssertNil(model.tabs.patch)
        XCTAssertEqual(model.layout, .split)
        XCTAssertEqual(model.review.section, .notes)
        guard case .changes = model.tabs.active.content else { return XCTFail() }
    }

    @MainActor
    func testSwitchCancelsAnUnfinishedWindowPicker() async {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        tabs.show(.app)
        let session = WindowCapture()
        tabs.appWindow.connect(session)
        tabs.show(.changes)
        XCTAssertFalse(tabs.appWindow.active)
        XCTAssertNil(session.receive)
    }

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
        try await waitFor { browser.title == "Fixture" }
        XCTAssertEqual(browser.title, "Fixture")

        browser.picking = true
        let point = CGPoint(x: 40, y: 40)
        browser.highlight(.zero, in: size)
        browser.highlight(point, in: size)
        try await waitFor { browser.hover?.tag == "button" }
        let drag = CGSize(width: 16, height: 12)
        browser.pick(start: point, delta: drag, in: size) { _ in XCTFail("Move opened the editor") }
        browser.highlight(.zero, in: size)
        browser.endHover()
        try await waitFor { browser.history.current != nil || browser.issue != nil }
        XCTAssertNil(browser.hover)
        let value = try XCTUnwrap(browser.history.current)
        XCTAssertEqual(value.tag, "button")
        XCTAssertFalse(value.summary.contains("private label"))
        XCTAssertEqual(value.offset, drag)
        XCTAssertEqual(browser.webView.title, "Fixture")
        _ = try await browser.webView.evaluateJavaScript("document.title = 'Updated'")
        try await waitFor { browser.title == "Updated" }

        browser.tool = .comment
        let surface = browser.surfaceID
        browser.pick(start: point, delta: .zero, in: size) { _ in XCTFail("Stale comment attached") }
        browser.zoom = 90
        XCTAssertNotEqual(browser.surfaceID, surface)
        browser.tool = .region
        var region: SurfaceSelection?
        browser.pick(start: point, delta: drag, in: size) { region = $0 }
        try await waitFor { region != nil || browser.issue != nil }
        XCTAssertEqual(region?.isRegion, true)
        browser.webView(browser.webView, didStartProvisionalNavigation: nil)
        XCTAssertFalse(browser.picking)
        XCTAssertNil(browser.history.current)
        XCTAssertFalse(browser.history.canUndo)
    }

    @MainActor
    func testSessionSwitchRestoresOnlyItsOwnTabsAndNotes() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching rexy-server executable.")
        }
        _ = NSApplication.shared
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = root.appendingPathComponent("Sample")
        try files.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let server = try await Workspace.connect(binary: URL(fileURLWithPath: path), root: project,
                                                 state: root.appendingPathComponent("state"), offline: true)
        do {
            try await exerciseSessionSwitch(server, project: project)
        } catch {
            await server.close()
            throw error
        }
        await server.close()
    }

    @MainActor
    private func exerciseSessionSwitch(_ server: Workspace, project: URL) async throws {
        let model = DesktopModel()
        await model.resume(server, root: project)
        let first = try XCTUnwrap(model.sessionID)
        model.newBrowser()
        let tab = model.tabs.active.id
        model.draft = "Compare these"
        for label in ["AXButton", "AXGroup"] {
            model.attach(Annotation(tabID: tab, control: label))
        }
        let firstMessage = model.message
        model.select("")
        try await waitFor { !model.connecting }
        XCTAssertNotNil(model.error)
        XCTAssertEqual(model.sessionID, first)
        XCTAssertEqual(model.tabs.active.id, tab)
        XCTAssertEqual(model.message, firstMessage)
        let capture = WindowCapture()
        model.tabs.appWindow.connect(capture)
        let second = UUID().uuidString
        model.select(second)
        XCTAssertNil(capture.receive)
        try await waitFor { !model.connecting }
        XCTAssertEqual(model.sessionID, second)
        XCTAssertTrue(model.message.isEmpty)
        XCTAssertFalse(model.tabs.items.contains { $0.id == tab })

        model.select(first)
        try await waitFor { !model.connecting }
        XCTAssertEqual(model.tabs.active.id, tab)
        XCTAssertEqual(model.message, firstMessage)
        model.tabs.close(model.tabs.active)
        XCTAssertEqual(model.annotations.count, 2)
        var edited = try XCTUnwrap(model.annotations.first)
        edited.note = "More spacing"
        model.attach(edited)
        XCTAssertEqual(model.annotations.count, 2)
        model.remove(edited)
        XCTAssertEqual(model.annotations.map(\.context), ["AXGroup"])
        model.send()
        try await waitFor { !model.sending }
        XCTAssertNil(model.error)
        XCTAssertTrue(model.message.isEmpty)
        let page = try await server.events(first, after: 0)
        XCTAssertEqual(page.events.first { $0.kind == "user" }?.text, "Compare these\n\nAXGroup")
    }

    @MainActor
    func testAnnotationReviewTracksOnlyTheDisplayedDiff() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching rexy-server executable.")
        }
        _ = NSApplication.shared
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = root.appendingPathComponent("Site")
        try files.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let file = project.appendingPathComponent("hero.css")
        try Data("h1 { margin: 0; }\n".utf8).write(to: file)
        let server = try await Workspace.connect(binary: URL(fileURLWithPath: path), root: project,
                                                 state: root.appendingPathComponent("state"), offline: true)
        do {
            try await exerciseDecisions(server, project: project, file: file)
        } catch {
            await server.close()
            throw error
        }
        await server.close()
    }

    @MainActor
    private func exerciseDecisions(_ server: Workspace, project: URL, file: URL) async throws {
        let model = DesktopModel()
        await model.resume(server, root: project)
        let value = try XCTUnwrap(SurfaceSelection(tag: "h1", geometry: [20, 20, 40, 40, 600, 400],
                                               viewport: CGSize(width: 600, height: 400),
                                               offset: CGSize(width: 10, height: 12)))
        var first: ReviewedEdit?
        for count in 1...2 {
            model.attach(Annotation(tabID: model.tabs.active.id, surfaceID: UUID(), selection: value, origin: nil))
            let prompt = try ReviewRequest.offlineMove(message: model.message, path: "hero.css",
                                                        selector: "h1", selection: value)
            model.send(proposal: prompt)
            try await waitFor { !model.sending && model.review.pending == count && model.review.diff != nil }
            XCTAssertTrue(model.annotations.isEmpty)
            XCTAssertTrue(model.review.enabled)
            XCTAssertEqual(model.review.section, .edits)
            let current = try XCTUnwrap(model.review.displayed)
            XCTAssertTrue(model.review.canDecide(current))
            if count == 1 { first = current }
        }
        let previous = try XCTUnwrap(first)
        let current = try XCTUnwrap(model.review.displayed)
        XCTAssertNotEqual(previous.edit.id, current.edit.id)
        XCTAssertFalse(model.review.canDecide(previous))
        await model.decide(previous, approve: true)
        await model.decide(current, approve: false)
        XCTAssertEqual(model.review.current?.state, .rejected)
        XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), "h1 { margin: 0; }\n")
        model.showEdits(previous.edit)
        try await waitFor { model.review.canDecide(previous) }
        await model.decide(previous, approve: true)
        XCTAssertEqual(model.review.current?.state, .applied)
        XCTAssertTrue(try String(contentsOf: file, encoding: .utf8).contains("translate: 10px 12px;"))
    }

    @MainActor
    private func waitFor(_ condition: () -> Bool) async throws {
        let clock = ContinuousClock()
        let deadline = clock.now + .seconds(12)
        while !condition() {
            if clock.now >= deadline { throw ClientError("Desktop fixture timed out") }
            try await Task.sleep(for: .milliseconds(50))
        }
    }
}

extension WorkspaceTabsTests {
    @MainActor
    func testReorderReopenAndRestoreWithoutNavigation() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        let browser = tabs.active
        guard case .browser(let web) = browser.content else { return XCTFail() }
        web.address = "https://example.org/page?secret=yes#token"
        tabs.reorder(browser.id, to: tabs.items[2].id)
        XCTAssertEqual(tabs.items[2].id, browser.id)
        let file = tabs.items[0]
        tabs.close(file)
        tabs.reopen()
        XCTAssertEqual(tabs.active.title, "Files")
        let root = URL(fileURLWithPath: "/tmp")
        let entry = SavedTab(browser, root: root)
        XCTAssertEqual(entry.value, "https://example.org/page")
        tabs.restore([entry], root: root)
        guard case .browser(let restored) = tabs.active.content else { return XCTFail() }
        XCTAssertNil(restored.webView.url)
    }
}

extension WorkspaceTabsTests {
    @MainActor
    func testInspectAndPreviewWithoutRewritingStyles() async throws {
        _ = NSApplication.shared
        let browser = BrowserModel(store: .nonPersistent())
        defer { browser.close() }
        browser.webView.frame = CGRect(x: 0, y: 0, width: 600, height: 400)
        browser.webView.loadHTMLString("""
            <!doctype html><main style="display:flex;padding:12px">
            <button style="width:100px;height:40px">Local label</button>
            <input type="password" value="sensitive"></main>
            """, baseURL: nil)
        try await waitFor { browser.pageLoaded }
        browser.picking = true
        browser.locate("select", value: "button")
        try await waitFor { browser.history.current?.tag == "button" }
        let target = try XCTUnwrap(browser.history.current)
        XCTAssertEqual(target.localLabel, "Local label")
        let attachment = browser.annotation(tabID: UUID(), selection: target)
        XCTAssertFalse(attachment.text.contains("Local label"))
        let moved = target.moved(by: CGSize(width: 14, height: 0))
        browser.history.record(moved)
        browser.preview(moved)
        let script = "document.querySelector('button').getBoundingClientRect().left"
        let shifted = try await browser.webView.evaluateJavaScript(script) as? NSNumber
        XCTAssertEqual(try XCTUnwrap(shifted).doubleValue, Double(target.sourceFrame.minX) + 14, accuracy: 0.5)
        browser.preview(nil)
        try await waitFor { !browser.previewing }
        let restored = try await browser.webView.evaluateJavaScript(script) as? NSNumber
        XCTAssertEqual(try XCTUnwrap(restored).doubleValue, Double(target.sourceFrame.minX), accuracy: 0.5)
        let style = try await browser.webView.evaluateJavaScript("document.querySelector('button').getAttribute('style')")
        XCTAssertEqual(style as? String, "width:100px;height:40px")
        browser.locate("parent")
        try await waitFor { browser.history.current?.tag == "main" }
        XCTAssertEqual(browser.layout?.display, "flex")
        XCTAssertNil(browser.layout?.label)
        browser.locate("child")
        try await waitFor { browser.history.current?.tag == "button" }
        browser.locate("select", value: "input")
        try await waitFor { browser.history.current?.tag == "input" }
        XCTAssertNil(browser.history.current?.localLabel)
        browser.locate("select", value: "button")
        browser.cancelLookup()
        _ = try await browser.webView.evaluateJavaScript("document.title")
        XCTAssertEqual(browser.history.current?.tag, "input")
    }
}
