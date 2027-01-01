import AppKit
import RexyClient
import WebKit
import XCTest
@testable import RexyDesktop

@MainActor
final class PreviewTests: XCTestCase {
    private func waitFor(_ condition: () -> Bool, line: UInt = #line) async throws {
        let clock = ContinuousClock()
        let deadline = clock.now + .seconds(8)
        while !condition() {
            if clock.now >= deadline {
                XCTFail("Preview timed out", line: line)
                throw ClientError("Preview timed out at line \(line)")
            }
            try await Task.sleep(for: .milliseconds(30))
        }
    }

    private func withPage(_ check: (BrowserModel, URL) async throws -> Void) async throws {
        _ = NSApplication.shared
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try "First".write(to: file, atomically: true, encoding: .utf8)
        defer { try? FileManager.default.removeItem(at: file) }
        let server = Process()
        server.executableURL = URL(fileURLWithPath: "/usr/bin/python3")
        // WebKit can preconnect. An idle socket must not block a second request.
        server.arguments = ["-u", "-c", """
            from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
            import sys, pathlib
            class Page(BaseHTTPRequestHandler):
                def do_POST(self):
                    self.rfile.read(int(self.headers['Content-Length']))
                    self.page('Submitted')
                def do_GET(self):
                    if self.path == '/@vite/client':
                        self.send_response(200)
                        self.send_header('Content-Type', 'text/javascript')
                        self.end_headers()
                        return
                    self.page(pathlib.Path(sys.argv[1]).read_text())
                def page(self, title):
                    overlay = '<vite-error-overlay></vite-error-overlay>' if title == 'overlay' else ''
                    data = (f'<!doctype html><title>{title}</title><body style="height:280vh">'
                            f'{overlay}<form method="post" action="/submit"><input name="q" value="test"></form>').encode()
                    self.send_response(500 if title == 'broken' else 200)
                    self.send_header('Content-Type', 'text/html')
                    self.send_header('Content-Length', str(len(data)))
                    self.end_headers()
                    self.wfile.write(data)
                def log_message(self, *args): pass
            server = ThreadingHTTPServer(('127.0.0.1', 0), Page)
            print(server.server_port)
            server.serve_forever()
            """, file.path]
        let pipe = Pipe()
        server.standardOutput = pipe
        try server.run()
        defer { server.terminate(); server.waitUntilExit() }
        let port = String(decoding: pipe.fileHandleForReading.availableData, as: UTF8.self)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let browser = BrowserModel(store: .nonPersistent(), recentSites: RecentSites(defaults: defaults))
        defer { browser.close() }
        browser.webView.frame = CGRect(x: 0, y: 0, width: 640, height: 480)
        browser.address = "http://127.0.0.1:\(try XCTUnwrap(Int(port)))/page"
        browser.navigate()
        try await waitFor { browser.pageLoaded }
        _ = try await browser.webView.evaluateJavaScript("scrollTo(0,320)")
        try await check(browser, file)
    }

    func testPositionAppliesOnlyAfterOpeningTheExactSavedPage() async throws {
        try await withPage { browser, _ in
            try await waitFor { browser.position.top == 320 }
            let saved = browser.position
            for suffix in ["", "/other", "?token=test"] {
                let restored = BrowserModel(store: .nonPersistent(), recentSites: browser.recentSites)
                defer { restored.close() }
                restored.webView.frame = browser.webView.frame
                restored.address = browser.address
                restored.restorePosition(saved)
                XCTAssertNil(restored.webView.url)
                restored.address += suffix
                restored.navigate()
                try await waitFor { restored.pageLoaded }
                let top = try await restored.webView.evaluateJavaScript("scrollY")
                XCTAssertEqual(top as? Int, suffix.isEmpty ? 320 : 0)
                if !suffix.isEmpty { XCTAssertNil(restored.position.top) }
            }
        }
    }

    func testAppliedHistoryAndFailureRecovery() async throws {
        try await withPage { browser, file in
            let history = browser.historyImages
            browser.prepareComparison()
            try "Second".write(to: file, atomically: true, encoding: .utf8)
            browser.refreshAfterEdit()
            try await waitFor { !browser.updatingPreview }
            let original = try XCTUnwrap(history.original)
            XCTAssertEqual(original.id, history.previous?.id)
            XCTAssertEqual(original.position.scroll.y, 320)
            XCTAssertTrue(original.position.aligns(with: try XCTUnwrap(history.latest).position))
            XCTAssertEqual(browser.webView.title, "Second")
            browser.prepareComparison()
            try "broken".write(to: file, atomically: true, encoding: .utf8)
            browser.refreshAfterEdit()
            try await waitFor { browser.canRetryPreview && !browser.loading }
            XCTAssertTrue(browser.issue?.contains("500") == true)
            XCTAssertEqual(history.previous?.id, original.id)
            try "Third".write(to: file, atomically: true, encoding: .utf8)
            browser.retryPreview()
            try await waitFor { !browser.updatingPreview }
            XCTAssertEqual(browser.webView.title, "Third")
            XCTAssertEqual(history.original?.id, original.id)
            XCTAssertNotEqual(try XCTUnwrap(history.previous).id, original.id)
            XCTAssertEqual(history.latest?.position.scroll.y, 320)
            XCTAssertFalse(browser.needsRefresh)
            browser.prepareComparison()
            browser.unlinkPreview()
            XCTAssertNil(history.original)
            XCTAssertNil(history.latest)
            XCTAssertNil(browser.comparison)
        }
    }

    func testRefreshProtectsDraftAddressNotesAndFormEvenOnKeyboardReload() async throws {
        try await withPage { browser, file in
            let address = browser.address
            browser.address = "unfinished"
            browser.refreshAfterEdit()
            XCTAssertTrue(browser.needsRefresh)
            XCTAssertEqual(browser.address, "unfinished")
            browser.address = address
            browser.refreshAfterEdit(hasNotes: true)
            XCTAssertTrue(browser.refreshNotice?.contains("annotations") == true)
            _ = try await browser.webView.evaluateJavaScript("""
                const field = document.querySelector('input')
                field.value = 'draft'
                field.dispatchEvent(new Event('input'))
                """)
            try "Changed".write(to: file, atomically: true, encoding: .utf8)
            browser.refreshAfterEdit()
            try await waitFor { !browser.updatingPreview }
            browser.reload()
            XCTAssertTrue(browser.confirmRefresh)
            browser.confirmRefresh = false
            let value = try await browser.webView.evaluateJavaScript("document.querySelector('input').value")
            XCTAssertEqual(value as? String, "draft")
            XCTAssertEqual(browser.webView.title, "First")
            browser.reloadDeferred()
            try await waitFor { browser.pageLoaded && !browser.needsRefresh && !browser.updatingPreview }
            XCTAssertEqual(browser.webView.title, "Changed")
            XCTAssertNil(browser.historyImages.previous)
        }
    }

    func testFormSubmissionIsNeverReplayedByRefresh() async throws {
        try await withPage { browser, _ in
            _ = try await browser.webView.evaluateJavaScript("document.forms[0].submit()")
            try await waitFor { browser.pageLoaded && browser.webView.title == "Submitted" }
            XCTAssertEqual(browser.webView.url?.path, "/submit")
            browser.refreshAfterEdit()
            XCTAssertTrue(browser.needsRefresh)
            XCTAssertFalse(browser.canUpdatePreview)
            browser.reload()
            XCTAssertFalse(browser.confirmRefresh)
            XCTAssertFalse(browser.updatingPreview)
            XCTAssertTrue(browser.refreshNotice?.contains("resubmitting") == true)
        }
    }

    func testLateBuildOnlyAdvancesHistoryOnce() async throws {
        try await withPage { browser, file in
            browser.prepareComparison()
            browser.refreshAfterEdit()
            try await waitFor { browser.heldPreview != nil && browser.pageLoaded }
            try await Task.sleep(for: .milliseconds(500))
            XCTAssertNil(browser.historyImages.latest)
            try "Published".write(to: file, atomically: true, encoding: .utf8)
            try await waitFor { !browser.updatingPreview }
            let history = browser.historyImages
            XCTAssertEqual(history.original?.id, history.previous?.id)
            XCTAssertEqual(history.previous?.sample?.title, "First")
            XCTAssertEqual(history.latest?.sample?.title, "Published")
            XCTAssertEqual(history.latest?.position.scroll.y, 320)
            XCTAssertNil(browser.buildNotice)
        }
    }

    func testErrorOverlayAndUnchangedOutputKeepReferenceForRetry() async throws {
        try await withPage { browser, file in
            browser.prepareComparison()
            try "overlay".write(to: file, atomically: true, encoding: .utf8)
            browser.refreshAfterEdit()
            try await waitFor { !browser.updatingPreview }
            XCTAssertTrue(browser.buildNotice?.contains("error") == true)
            XCTAssertNil(browser.historyImages.latest)
            try "First".write(to: file, atomically: true, encoding: .utf8)
            browser.checkBuildAgain()
            try await waitFor { !browser.updatingPreview }
            XCTAssertTrue(browser.buildNotice?.contains("No visible") == true)
            XCTAssertNil(browser.historyImages.latest)
            try "Ready".write(to: file, atomically: true, encoding: .utf8)
            browser.checkBuildAgain()
            try await waitFor { !browser.updatingPreview }
            XCTAssertEqual(browser.historyImages.previous?.sample?.title, "First")
            XCTAssertEqual(browser.historyImages.latest?.sample?.title, "Ready")
        }
    }

    func testWaitingStopsOnInputAndNeverResumesAfterNavigation() async throws {
        try await withPage { browser, file in
            browser.refreshAfterEdit()
            try await waitFor { browser.heldPreview != nil && browser.pageLoaded }
            try await Task.sleep(for: .milliseconds(150))
            _ = try await browser.webView.evaluateJavaScript("""
                const field = document.querySelector('input')
                field.value = 'unsaved'
                field.dispatchEvent(new Event('input'))
                """)
            try "Second".write(to: file, atomically: true, encoding: .utf8)
            try await waitFor { !browser.updatingPreview }
            XCTAssertTrue(browser.needsRefresh)
            let value = try await browser.webView.evaluateJavaScript("document.querySelector('input').value")
            XCTAssertEqual(value as? String, "unsaved")
            browser.reloadDeferred()
            try await waitFor { !browser.updatingPreview && !browser.needsRefresh }
            browser.refreshAfterEdit()
            try await waitFor { browser.heldPreview != nil && browser.pageLoaded }
            browser.stopBuildCheck()
            XCTAssertFalse(browser.updatingPreview)
            XCTAssertNotNil(browser.buildNotice)
            browser.checkBuildAgain()
            try await waitFor { browser.heldPreview != nil && browser.pageLoaded }
            browser.address += "/other"
            browser.navigate()
            try await waitFor { browser.pageLoaded && browser.webView.url?.path == "/page/other" }
            try await Task.sleep(for: .milliseconds(1200))
            XCTAssertNil(browser.historyImages.latest)
            XCTAssertNil(browser.buildNotice)
            XCTAssertFalse(browser.updatingPreview)
        }
    }

    func testClientReloadProtectsDraftBeforeTheEditEvent() async throws {
        try await withPage { browser, file in
            _ = try await browser.webView.evaluateJavaScript("""
                const field = document.querySelector('input')
                field.value = 'draft'
                field.dispatchEvent(new Event('input'))
                """)
            browser.prepareComparison()
            try "Published".write(to: file, atomically: true, encoding: .utf8)
            _ = try await browser.webView.evaluateJavaScript("location.reload()")
            try await waitFor { browser.needsRefresh || browser.webView.title == "Published" }
            browser.refreshAfterEdit()
            try await waitFor { !browser.updatingPreview }
            let value = try await browser.webView.evaluateJavaScript("document.querySelector('input').value")
            XCTAssertEqual(value as? String, "draft")
            XCTAssertTrue(browser.needsRefresh)
            browser.reloadDeferred()
            try await waitFor { !browser.needsRefresh && !browser.updatingPreview }
            XCTAssertEqual(browser.webView.title, "Published")
        }
    }

    func testClientReloadRacingAnEditKeepsTheOriginalImage() async throws {
        try await withPage { browser, file in
            browser.prepareComparison()
            try "Published".write(to: file, atomically: true, encoding: .utf8)
            _ = try await browser.webView.evaluateJavaScript("location.reload()")
            browser.refreshAfterEdit()
            try await waitFor { browser.pageLoaded && browser.webView.title == "Published" && !browser.updatingPreview }
            XCTAssertNil(browser.buildNotice)
            XCTAssertEqual(browser.historyImages.previous?.sample?.title, "First")
            XCTAssertEqual(browser.historyImages.latest?.sample?.title, "Published")
        }
    }

    func testLiveClientCSSChangeDoesNotReloadPage() async throws {
        try await withPage { browser, _ in
            _ = try await browser.webView.callAsyncJavaScript("""
                const client = document.createElement('script')
                client.src = '/@vite/client'
                await new Promise(resolve => {
                    client.onload = client.onerror = resolve
                    document.head.append(client)
                })
                client.remove()
                """, arguments: [:], in: nil, contentWorld: .page)
            let live = await PreviewBuild.hasLiveClient(browser.webView)
            XCTAssertTrue(live)
            browser.prepareComparison()
            browser.refreshAfterEdit()
            try await waitFor { browser.heldPreview != nil }
            _ = try await browser.webView.evaluateJavaScript("document.body.style.background = 'orange'")
            try await waitFor { !browser.updatingPreview }
            let history = browser.historyImages
            XCTAssertNotNil(history.latest)
            XCTAssertNotEqual(history.original?.sample, history.latest?.sample)
            XCTAssertEqual(history.latest?.position.scroll.y, 320)
        }
    }

    func testOverlayRequiresMatchingScaleViewportAndPosition() {
        func position(_ width: CGFloat = 600, zoom: CGFloat = 1, y: CGFloat = 0) -> PreviewPosition {
            PreviewPosition(scroll: CGPoint(x: 0, y: y), size: CGSize(width: width, height: 500),
                            zoom: zoom, protected: false)
        }
        XCTAssertFalse(position().aligns(with: position(375)))
        XCTAssertFalse(position().aligns(with: position(zoom: 1.5)))
        XCTAssertFalse(position().aligns(with: position(y: 100)))
    }
}
