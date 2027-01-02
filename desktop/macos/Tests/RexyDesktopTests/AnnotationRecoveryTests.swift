import AppKit
import RexyClient
import XCTest
@testable import RexyDesktop

final class AnnotationRecoveryTests: XCTestCase {
    private let size = CGSize(width: 600, height: 400)
    private let page = URL(string: "http://127.0.0.1:38582/home?private=1")!

    func testAnnotationRecoveryPreservesChangesWithoutTransferringLabelConsent() throws {
        var original = try XCTUnwrap(SurfaceSelection(tag: "a", geometry: [80,80,100,30,600,400],
                                                      viewport: size, offset: .zero))
        original.localLabel = "Explore trails"
        original.editableText = original.localLabel
        original.webTargetID = 1
        var edited = original.resize(corner: 2, by: CGSize(width: 20, height: 10))
        edited = edited.nudged(by: CGSize(width: -5, height: 12)).replacingText(with: "Find a trail")
        var pin = Annotation(tabID: UUID(), surfaceID: UUID(), selection: edited, origin: page)
        pin.note = "Keep the spacing"
        pin.includeLabel = true
        let draft = try JSONDecoder().decode(Annotation.self, from: JSONEncoder().encode(pin))
        var fresh = try XCTUnwrap(SurfaceSelection(tag: "a", geometry: [100,90,120,40,300,200],
                                                   viewport: size, offset: .zero))
        fresh.webTargetID = 8
        fresh.localLabel = "Browse routes"
        let tab = UUID()
        let surface = UUID()
        let pageID = UUID()
        XCTAssertNil(draft.reselected(on: page, tabID: tab, surfaceID: surface, pageID: pageID, target: fresh))
        fresh.editableText = fresh.localLabel
        let other = try XCTUnwrap(URL(string: "http://127.0.0.1:38583/home"))
        XCTAssertNil(draft.reselected(on: other, tabID: tab, surfaceID: surface, pageID: pageID, target: fresh))
        let restored = try XCTUnwrap(draft.reselected(on: page, tabID: tab, surfaceID: surface, pageID: pageID, target: fresh))
        XCTAssertEqual(restored.id, pin.id)
        XCTAssertEqual(restored.note, pin.note)
        XCTAssertEqual(restored.tabID, tab)
        XCTAssertEqual(restored.pageID, pageID)
        XCTAssertEqual(restored.surfaceID, surface)
        XCTAssertEqual(restored.selection?.webTargetID, 8)
        XCTAssertEqual(restored.selection?.sourceFrame, fresh.sourceFrame)
        XCTAssertEqual(restored.selection?.sourceOffset, edited.sourceOffset)
        XCTAssertNotNil(edited.proposedSize)
        XCTAssertEqual(restored.selection?.proposedSize, edited.proposedSize)
        XCTAssertFalse(restored.includeLabel)
        XCTAssertTrue(restored.text.contains("Find a trail"))
        for hidden in ["Browse routes", "Explore trails", "/home", "private"] {
            XCTAssertFalse(restored.text.contains(hidden))
        }
    }

    func testAnnotationRecoveryRequiresANewRegion() throws {
        let rect = CGRect(x: 10, y: 20, width: 100, height: 40)
        let old = try XCTUnwrap(SurfaceSelection(region: rect, viewport: size, sourceSize: size))
        let larger = CGRect(x: 40, y: 40, width: 150, height: 45)
        let new = try XCTUnwrap(SurfaceSelection(region: larger, viewport: size, sourceSize: size))
        var pin = Annotation(tabID: UUID(), surfaceID: UUID(), selection: old, origin: page)
        pin.note = "Move this group"
        let snapshot = pin.text
        pin.detachWebTarget()
        XCTAssertEqual(snapshot, pin.text)
        XCTAssertNil(pin.surfaceID)
        let updated = try XCTUnwrap(pin.reselected(on: page, tabID: UUID(), surfaceID: UUID(), pageID: UUID(), target: new))
        XCTAssertEqual(updated.selection, new)
        XCTAssertEqual(new.webTitle, "Region · 150 × 45")
        XCTAssertEqual(updated.targetTitle, new.webTitle)
        XCTAssertEqual(updated.note, pin.note)
        XCTAssertNotEqual(updated.text, snapshot)
    }

    @MainActor
    func testCancelRestoresChatAndNotesAcrossLoadingAndRetry() throws {
        _ = NSApplication.shared
        let model = DesktopModel()
        defer { model.tabs.shutDown() }
        let browser = model.tabs.newBrowser()
        browser.address = page.absoluteString
        let target = try XCTUnwrap(SurfaceSelection(region: CGRect(x: 10, y: 20, width: 100, height: 40),
                                                     viewport: size, sourceSize: size))
        var saved = Annotation(tabID: model.tabs.active.id, surfaceID: UUID(), selection: target, origin: page)
        saved.detachWebTarget()
        model.annotations = [saved]
        let message = model.outgoingText
        model.layout = .chat
        model.reselect(saved)
        XCTAssertEqual(model.layout, .split)
        XCTAssertNil(model.commandBrowser)
        model.cancelReselection(in: browser)
        XCTAssertEqual(model.layout, .chat)
        XCTAssertNil(browser.reselection)

        model.tabs.show(.changes)
        model.showNotes()
        let notes = model.tabs.active.id
        model.reselect(saved, from: .context)
        XCTAssertNotEqual(model.tabs.active.id, notes)
        browser.webView(browser.webView, didStartProvisionalNavigation: nil)
        XCTAssertEqual(browser.reselecting, saved.id)
        browser.stopLoading()
        browser.webView(browser.webView, didStartProvisionalNavigation: nil)
        XCTAssertEqual(browser.reselecting, saved.id)
        model.cancelReselection(in: browser)
        XCTAssertFalse(browser.loading)
        XCTAssertFalse(browser.picking)
        XCTAssertNil(browser.reselection)
        XCTAssertEqual(model.tabs.active.id, notes)
        XCTAssertEqual(model.review.attachmentFocus, saved.id)
        XCTAssertTrue(model.review.showingDraft)
        XCTAssertEqual(model.outgoingText, message)
    }

    @MainActor
    private func waitFor(_ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(12)
        while !condition() {
            if ContinuousClock.now >= deadline { throw ClientError("Annotation recovery timed out") }
            try await Task.sleep(for: .milliseconds(50))
        }
    }

    @MainActor
    func testAnnotationRecoveryRejectsReplacedDOMHandleAndRestoresOnlyConfirmedNote() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(suite)
        let project = root.appendingPathComponent("Site")
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        let model = DesktopModel(server: URL(fileURLWithPath: path), sessionsDirectory: root.appendingPathComponent("state"),
                                 historyDefaults: defaults)
        defer {
            model.tabs.shutDown()
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: root)
        }
        model.openProject(project, offline: true)
        do {
            try await waitFor { !model.connecting && !model.organizing }
            try await checkRecovery(model)
        } catch {
            await model.workspace?.close()
            throw error
        }
        await model.workspace?.close()
    }

    @MainActor
    private func checkRecovery(_ model: DesktopModel) async throws {
        model.draft = "Keep this"
        model.revealWorkspace()
        let browser = model.tabs.newBrowser()
        let web = browser.webView
        let tab = model.tabs.active.id
        web.frame = CGRect(origin: .zero, size: size)
        web.loadHTMLString("<h1>Heading</h1><a style='display:inline-block'>Original</a>", baseURL: page)
        try await waitFor { browser.pageLoaded }
        let region = try XCTUnwrap(SurfaceSelection(region: CGRect(x: 10, y: 20, width: 100, height: 40),
                                                     viewport: size, sourceSize: size))
        let old = Annotation(tabID: tab, surfaceID: UUID(), selection: region, origin: page)
        model.annotations = [old]
        model.review.showingDraft = true
        model.reselect(old, from: .context)
        XCTAssertTrue(browser.picking)
        XCTAssertFalse(model.review.showingDraft)
        model.cancelReselection(in: browser)
        XCTAssertFalse(browser.picking)
        XCTAssertTrue(model.commandBrowser === browser)
        XCTAssertTrue(model.review.showingDraft)
        XCTAssertEqual(model.review.attachmentFocus, old.id)
        model.review.showingDraft = false
        model.annotations = []
        browser.picking = true
        browser.locate("select", value: "h1")
        try await waitFor { browser.history.current?.tag == "h1" }
        browser.nudge(CGSize(width: 0, height: 10))
        let heading = try XCTUnwrap(browser.history.current)
        model.stageWebChange(browser.annotation(tabID: tab, selection: heading), in: browser)
        browser.locate("select", value: "a")
        try await waitFor { browser.history.current?.tag == "a" }
        let link = try XCTUnwrap(browser.history.current)
        var pin = browser.annotation(tabID: tab, selection: link.replacingText(with: "New text"))
        pin.note = "Keep this too"
        model.stageWebChange(pin, in: browser)
        try await waitFor { browser.renderedFrames.count == 2 }
        let ids = model.annotations.map(\.id)
        let clone = "document.querySelector('a').outerHTML = '<a style=\"display:inline-block\">Original</a>'"
        _ = try await web.evaluateJavaScript(clone)
        browser.sizeChanged(size)
        try await waitFor { browser.history.current == nil }
        XCTAssertEqual(browser.history.placements.count, 1)
        XCTAssertFalse(model.isSavedSelection(model.annotations[0]))
        let saved = try XCTUnwrap(model.annotations.last)
        XCTAssertTrue(model.isSavedSelection(saved))
        XCTAssertEqual(saved.text, pin.text)
        let message = model.outgoingText
        model.review.showingDraft = true
        model.reselect(saved, from: .context)
        XCTAssertEqual(browser.reselecting, saved.id)
        XCTAssertNotNil(model.recoveryIssue(for: heading, replacing: saved, in: browser))
        model.cancelReselection(in: browser)
        XCTAssertTrue(browser.picking)
        XCTAssertTrue(model.review.showingDraft)
        XCTAssertEqual(model.review.attachmentFocus, saved.id)
        XCTAssertEqual(browser.history.placements[heading.webTargetID ?? -1], heading)
        XCTAssertEqual(model.outgoingText, message)
        model.reselect(saved, from: .context)
        func pick() async throws -> SurfaceSelection {
            var result: SurfaceSelection?
            browser.inspect(at: CGPoint(x: link.bounds.midX, y: link.bounds.midY), in: size, region: nil) { result = $0 }
            try await waitFor { result != nil }
            return try XCTUnwrap(result)
        }
        let first = try await pick()
        _ = try await web.evaluateJavaScript(clone)
        let stale = await model.confirmReselection(first, in: browser)
        XCTAssertFalse(stale)
        XCTAssertEqual(model.outgoingText, message)
        let fresh = try await pick()
        let applied = await model.confirmReselection(fresh, in: browser)
        XCTAssertTrue(applied)
        XCTAssertTrue(model.review.showingDraft)
        XCTAssertEqual(model.review.attachmentFocus, saved.id)
        try await waitFor { browser.renderedFrames.count == 2 }
        let actual = try await web.evaluateJavaScript("document.querySelector('a').textContent")
        XCTAssertEqual(actual as? String, "New text")
        XCTAssertEqual(model.annotations.map(\.id), ids)
        XCTAssertEqual(model.annotations.last?.note, pin.note)
        XCTAssertEqual(model.draft, "Keep this")
        XCTAssertNil(browser.reselecting)
        XCTAssertEqual(browser.history.placements[heading.webTargetID ?? -1], heading)
    }
}
