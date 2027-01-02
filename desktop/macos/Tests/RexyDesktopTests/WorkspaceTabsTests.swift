import AppKit
@testable import RexyClient
import WebKit
import XCTest
@testable import RexyDesktop

final class WorkspaceTabsTests: XCTestCase {
    @MainActor
    func testComposerMenuKeepsStableLabelsAndReflectsPlanState() async throws {
        _ = NSApplication.shared
        let model = DesktopModel()
        defer { model.tabs.shutDown() }
        let composer = ComposerAddMenu(model: model, editingGoal: .constant(false))
        let commands = composer.makeCoordinator()
        let menu = ComposerAddMenu.makeMenu(commands)
        func titles() -> [String] {
            // Opening a pull-down invokes the delegate. NSMenu.update() only validates items.
            menu.delegate?.menuNeedsUpdate?(menu)
            return menu.items.dropFirst().filter { !$0.isSeparatorItem }.map(\.title)
        }
        XCTAssertEqual(titles(), ["Files", "Context", "Knowledge bases", "Goal", "Plan"])
        XCTAssertGreaterThanOrEqual(menu.size.width, 212)
        XCTAssertEqual(menu.item(withTitle: "Files")?.keyEquivalent, "")
        let plan = try XCTUnwrap(menu.item(withTitle: "Plan"))
        XCTAssertEqual(plan.state, .off)
        model.options.goal = "Read the project brief"
        commands.plan()
        XCTAssertEqual(titles(), ["Files", "Context", "Knowledge bases", "Goal", "Plan"])
        XCTAssertEqual(plan.state, .on)
    }

    @MainActor
    func testFileDropValidatesEveryItemBeforeChangingTabsOrDraft() async throws {
        guard let server = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        _ = NSApplication.shared
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = root.appendingPathComponent("Sample")
        try files.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let first = project.appendingPathComponent("one.txt")
        let second = project.appendingPathComponent("two.txt")
        let outside = root.appendingPathComponent("outside.txt")
        let link = project.appendingPathComponent("link")
        for file in [first, second, outside] { try Data().write(to: file) }
        try files.createSymbolicLink(at: link, withDestinationURL: outside)
        let remote = try XCTUnwrap(URL(string: "https://example.invalid/text"))
        let model = DesktopModel(server: URL(fileURLWithPath: server), sessionsDirectory: root.appendingPathComponent("state"))
        model.openProject(project, offline: true)
        try await waitFor { !model.connecting }
        model.draft = "Existing draft"
        let active = model.tabs.active.id
        let note = Annotation(tabID: active, control: "AXButton")
        model.attach(note)
        let tabs = model.tabs.items.map(\.id)
        for invalid in [outside, link, project, remote, project.appendingPathComponent("missing")] {
            for urls in [[first, invalid], [invalid, first]] {
                XCTAssertFalse(model.attachFiles(urls))
                XCTAssertNotNil(model.error)
                XCTAssertEqual(model.tabs.items.map(\.id), tabs)
                XCTAssertEqual(model.tabs.active.id, active)
                XCTAssertEqual(model.annotations.map(\.id), [note.id])
                XCTAssertEqual(model.draft, "Existing draft")
                model.error = nil
            }
        }
        XCTAssertFalse(model.attachFiles([]))
        XCTAssertTrue(model.attachFiles([first, second]))
        XCTAssertEqual(model.annotations.map(\.context), ["AXButton", "Project file: one.txt", "Project file: two.txt"])
        XCTAssertEqual(model.tabs.active.id, model.annotations.last?.tabID)
        XCTAssertEqual(model.tabs.items.count, tabs.count + 2)
        let pin = try XCTUnwrap(model.annotations.last)
        let message = model.message
        model.tabs.close(model.tabs.active)
        model.reveal(pin)
        XCTAssertEqual(model.tabs.active.title, "two.txt")
        model.tabs.close(model.tabs.active)
        let survivor = model.tabs.active.id
        try files.removeItem(at: second)
        XCTAssertNotNil(model.tabs.reopen())
        XCTAssertEqual(model.tabs.active.id, survivor)
        try files.createSymbolicLink(at: second, withDestinationURL: outside)
        model.reveal(pin)
        XCTAssertNotNil(model.error)
        XCTAssertEqual(model.tabs.active.id, survivor)
        XCTAssertEqual(model.message, message)
        await model.workspace?.close()
    }

    func testDefaultAndConstrainedColumnWidths() {
        let standard = WorkspaceColumns(width: 1440, showsSidebar: true, split: true, sidebarWidth: nil, chatWidth: nil)
        XCTAssertEqual(standard.sidebar, 259)
        XCTAssertEqual(standard.chat, 461)
        XCTAssertEqual(standard.sidebarRange, 184...320)
        XCTAssertEqual(standard.chatRange, 320...764)
        let minimum = WorkspaceColumns(width: 970, showsSidebar: true, split: true, sidebarWidth: 310, chatWidth: 700)
        XCTAssertEqual(minimum.chat, 320)
        XCTAssertEqual(minimum.chatRange, 320...320)
        XCTAssertEqual(970 - minimum.sidebar - minimum.chat - 2, 415)
        let hidden = WorkspaceColumns(width: 970, showsSidebar: false, split: false, sidebarWidth: 200, chatWidth: 400)
        XCTAssertEqual(hidden.chat, 970)
    }

    @MainActor
    func testClosingTabsOnTheRightReleasesCaptureAndSelectsSurvivor() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        tabs.newBrowser()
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
    func testDraftReviewPreservesPatchAndWorkspaceSelection() async {
        _ = NSApplication.shared
        let model = DesktopModel()
        model.tabs.show(.changes)
        let notes = model.tabs.active.id
        let patch = URL(fileURLWithPath: "/sample.patch")
        model.tabs.patch = patch
        model.layout = .chat
        model.review.section = .edits
        model.showNotes()
        XCTAssertTrue(model.review.showingDraft)
        XCTAssertEqual(model.tabs.patch, patch)
        XCTAssertEqual(model.layout, .chat)
        XCTAssertEqual(model.review.section, .edits)
        XCTAssertEqual(model.tabs.active.id, notes)
        model.revealWorkspace()
        model.toggleSidebar()
        model.toggleWorkspaceFocus()
        model.draft = "Ask first"
        model.revealConversation()
        XCTAssertEqual(model.layout, .split)
        XCTAssertFalse(model.showsSidebar)
        XCTAssertEqual(model.tabs.active.id, notes)
        XCTAssertEqual(model.draft, "Ask first")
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
    func testTabsPreserveWebViewsAndClosingLastTabLeavesAnEmptyWorkspace() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        tabs.newBrowser()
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
        XCTAssertTrue(tabs.items.isEmpty)
        tabs.cycle(1)
        XCTAssertTrue(tabs.items.isEmpty)
        XCTAssertTrue(tabs.canReopen)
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
        XCTAssertTrue(model.workspaceTools.contains(.files))
        XCTAssertTrue(model.workspaceTools.contains(.changes))
        XCTAssertTrue(model.workspaceTools.contains(.quickOpen))
        model.execute(.move(12, 8))
        XCTAssertTrue(model.tabs.items.isEmpty)
        XCTAssertEqual(model.layout, .chat)
        model.error = nil
        try Data("a\nb\nc".utf8).write(to: project.appendingPathComponent("first.md"))
        model.openSource("first.md", at: 3)
        XCTAssertEqual(model.tabs.lineRequest?.lines, 3...3)
        let firstTabs = model.tabs
        model.layout = .workspace
        let other = UUID().uuidString
        model.select(other)
        try await waitFor { !model.connecting }
        XCTAssertEqual(model.sessionID, other)
        XCTAssertNil(model.tabs.lineRequest)
        model.select(first)
        try await waitFor { !model.connecting }
        XCTAssertTrue(model.tabs === firstTabs)
        XCTAssertEqual(model.layout, .workspace)
        model.showSearch()
        model.openHistory(try XCTUnwrap(model.root), id: other)
        try await waitFor { !model.connecting }
        XCTAssertFalse(model.showingSearch)
        XCTAssertEqual(model.sessionID, other)
        model.select(first)
        try await waitFor { !model.connecting }
        XCTAssertEqual(model.layout, .workspace)
        model.toggleWorkspaceFocus()
        XCTAssertNil(model.tabs.lineRequest)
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
        XCTAssertEqual(model.draftStatus(first).count, 2)
        let scope = ConversationSearchScope(model, query: "COMPARE", filters: .init(field: .drafts))
        XCTAssertEqual(scope.results().map { $0.id.id }, [first])
        XCTAssertEqual(scope.results().first?.match?.excerpt, "Compare these")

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
        let sent = page.events.first { $0.kind == "user" }
        XCTAssertEqual(sent?.text, "Compare these\n\nAXGroup")
        let match = try await server.messageMatch(in: first, term: "axgroup", offline: true)
        XCTAssertNotNil(match)
        let otherMatch = try await server.messageMatch(in: other, term: "axgroup", offline: true)
        XCTAssertNil(otherMatch)
        XCTAssertEqual(model.draftStatus(first).count, 0)
        try await exerciseMultipleMoves(model)
    }

    @MainActor
    private func exerciseMultipleMoves(_ model: DesktopModel) async throws {
        let browser = model.tabs.newBrowser()
        defer { browser.close() }
        browser.webView.frame = CGRect(x: 0, y: 0, width: 600, height: 400)
        browser.webView.loadHTMLString("""
            <!doctype html><h1 style="position:absolute;top:100px;margin:0">Heading</h1>
            <p style="position:absolute;top:200px;margin:0">Paragraph</p>
            """, baseURL: nil)
        try await waitFor { browser.pageLoaded }
        browser.picking = true
        browser.locate("select", value: "h1")
        try await waitFor { browser.history.current?.tag == "h1" }
        browser.nudge(CGSize(width: 0, height: -8))
        let move = try XCTUnwrap(model.pendingWebSelection)
        model.stageWebChange(move, in: browser)
        XCTAssertEqual(model.annotations.count, 1)
        browser.undo()
        XCTAssertTrue(model.annotations.isEmpty)
        XCTAssertTrue(model.message.isEmpty)
        browser.redo()
        XCTAssertEqual(model.annotations.count, 1)
        XCTAssertEqual(model.annotations.first?.selection, move.selection)
        model.remove(try XCTUnwrap(model.annotations.first))
        browser.undo()
        XCTAssertTrue(model.annotations.isEmpty)
        browser.redo()
        XCTAssertTrue(model.annotations.isEmpty)
        for (tag, delta) in [("h1", -10), ("p", 12)] {
            browser.locate("select", value: tag)
            try await waitFor { browser.history.current?.tag == tag }
            browser.nudge(CGSize(width: 0, height: delta))
            var item = try XCTUnwrap(model.pendingWebSelection)
            item.note = "Adjust " + tag
            model.attach(item)
        }

        func check(_ tops: [Int], line: UInt = #line) async throws {
            let actual = try await browser.webView.evaluateJavaScript(
                "Array.from(document.querySelectorAll('h1,p'), n => n.getBoundingClientRect().top)")
            XCTAssertEqual(actual as? [Int], tops, line: line)
        }
        try await check([90, 212])
        XCTAssertTrue(model.otherWebMoves.isEmpty)
        let active = try XCTUnwrap(model.sessionID)
        XCTAssertEqual(model.draftMatch(active, term: "Adjust p")?.excerpt, "Adjust p")
        // Drag the heading while the paragraph is still selected.
        browser.pick(start: CGPoint(x: 25, y: 100), delta: CGSize(width: 0, height: -5),
                     in: browser.webView.bounds.size) { _ in XCTFail("Unexpected editor") }
        try await waitFor { browser.history.current?.tag == "h1" }
        XCTAssertEqual(browser.history.current?.sourceFrame.minY, 100)
        XCTAssertEqual(browser.history.current?.offset.height, -15)
        try await check([85, 212])
        XCTAssertNil(model.pendingWebSelection)
        XCTAssertEqual(model.annotations.map(\.note), ["Adjust h1", "Adjust p"])
        XCTAssertTrue(model.message.contains("Proposed offset (0, -15)"))
        XCTAssertTrue(model.message.contains("Proposed offset (0, 12)"))
        XCTAssertFalse(model.message.contains("Heading"))
        XCTAssertTrue(model.annotations.compactMap(\.image).isEmpty)
        browser.undo()
        XCTAssertEqual(browser.history.current?.tag, "p")
        XCTAssertTrue(model.otherWebMoves.isEmpty)
        try await check([90, 212])
        XCTAssertTrue(model.message.contains("Proposed offset (0, -10)"))
        browser.redo()
        try await check([85, 212])
        model.remove(try XCTUnwrap(model.annotations.last))
        try await check([85, 200])
        browser.nudge(CGSize(width: 0, height: 2))
        browser.locate("select", value: "h1")
        try await waitFor { browser.history.current?.tag == "h1" }
        XCTAssertEqual(model.otherWebMoves.map { $0.selection?.tag }, ["p"])
        try await check([85, 202])
        browser.picking = false
        try await check([100, 200])
        XCTAssertTrue(model.message.contains("Proposed offset (0, -15)"))
        XCTAssertNil(browser.issue)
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
        let review = ReviewModel()
        review.requested("paused", revising: nil)
        let interrupted = try JSONDecoder().decode(EventPage.self, from: Data("""
        {"mode":"review","events":[{"kind":"user","sequence":1,"messageId":"paused"},
        {"kind":"suspended","sequence":2,"reason":"user_paused"}],"through":2,"more":false,"paused":true}
        """.utf8))
        review.receive(interrupted, messages: interrupted.events, session: "test", on: server)
        XCTAssertEqual(review.waiting, "paused")
        XCTAssertNil(review.responseWithoutEdit)
        let resumed = try JSONDecoder().decode(EventPage.self, from: Data("""
        {"mode":"review","events":[{"kind":"suspended","sequence":3,"reason":"provider_retry_scheduled"},
        {"kind":"assistant","sequence":4,"text":"Which heading?"}],"through":4,"more":false}
        """.utf8))
        review.receive(resumed, messages: interrupted.events + resumed.events, session: "test", on: server)
        XCTAssertEqual(review.responseWithoutEdit?.sequence, 4)
        XCTAssertNil(review.waiting)

        review.requested("test", revising: nil)
        let page = try JSONDecoder().decode(EventPage.self, from: Data("""
        {"mode":"review","events":[{"kind":"assistant","sequence":1},
        {"kind":"user","sequence":2,"messageId":"test"},
        {"kind":"assistant","sequence":3,"text":"Which link?"}],"through":3,"more":false}
        """.utf8))
        review.receive(page, messages: page.events, session: "test", on: server)
        XCTAssertNil(review.waiting)
        XCTAssertEqual(review.responseWithoutEdit?.sequence, 3)
        let next = try JSONDecoder().decode(EventPage.self, from: Data("""
        {"mode":"review","events":[{"kind":"user","sequence":4}],"through":4,"more":false}
        """.utf8))
        review.receive(next, messages: page.events + next.events, session: "test", on: server)
        XCTAssertNil(review.responseWithoutEdit)
        review.requested("next", revising: nil)
        XCTAssertNil(review.responseWithoutEdit)
        let model = DesktopModel()
        await model.resume(server, root: project)
        let value = try XCTUnwrap(SurfaceSelection(tag: "h1", geometry: [20, 20, 40, 40, 600, 400],
                                               viewport: CGSize(width: 600, height: 400),
                                               offset: CGSize(width: 10, height: 12)))
        let fileNote = Annotation(tabID: model.tabs.active.id, file: file, path: "hero.css")
        model.attach(fileNote)
        model.execute(.review)
        XCTAssertFalse(model.proposing)
        XCTAssertEqual(model.error, model.proposalIssue)
        XCTAssertTrue(model.proposalIssue?.contains("dragged web element") == true)
        model.error = nil
        model.remove(fileNote)
        var first: ReviewedEdit?
        let source = model.tabs.newBrowser()
        let sourceTab = model.tabs.active
        for count in 1...2 {
            model.tabs.select(sourceTab)
            source.picking = true
            model.attach(source.annotation(tabID: sourceTab.id, selection: value))
            XCTAssertNil(model.proposalIssue)
            XCTAssertTrue(model.showsComposerProposal)
            model.requestProposal()
            XCTAssertTrue(model.proposing)
            model.proposing = false
            let prompt = try ReviewRequest.offlineMove(message: model.message, path: "hero.css",
                                                        selector: "h1", selection: value)
            model.send(proposal: prompt)
            try await waitFor { !model.sending && model.review.pending == count && model.review.diff != nil }
            XCTAssertNil(model.review.waiting)
            XCTAssertNil(model.review.responseWithoutEdit)
            XCTAssertTrue(model.annotations.isEmpty)
            XCTAssertTrue(model.review.enabled)
            XCTAssertEqual(model.review.section, .edits)
            let current = try XCTUnwrap(model.review.displayed)
            XCTAssertTrue(model.review.canDecide(current))
            XCTAssertNil(model.singleReviewLink)
            model.layout = .chat
            XCTAssertEqual(model.singleReviewLink?.id, count == 1 ? current.edit.id : nil)
            model.showChanges()
            if count == 1 { first = current }
        }
        let previous = try XCTUnwrap(first)
        let current = try XCTUnwrap(model.review.displayed)
        await model.review.loadHistory(session: try XCTUnwrap(model.sessionID), on: server)
        XCTAssertNil(model.review.historyIssue)
        XCTAssertEqual(model.review.items.count, 2)
        XCTAssertEqual(model.review.displayed, current)
        XCTAssertNotNil(model.review.sources[current.edit.id])
        XCTAssertNotNil(model.review.sources[previous.edit.id])
        XCTAssertNotEqual(previous.edit.id, current.edit.id)
        XCTAssertEqual(model.review.nextPending, previous.edit)
        XCTAssertFalse(model.review.canDecide(previous))
        let line = try XCTUnwrap(model.review.diff?.lines.first { $0.new != nil })
        let pin = Annotation(tabID: model.tabs.active.id, edit: current.edit, line: line,
                             location: "Proposed L1", excerpt: line.text)
        XCTAssertTrue(pin.label.hasPrefix("#\(current.edit.id) · hero.css"))
        XCTAssertEqual(pin.reviewLine?.belongs(to: previous.edit), false)
        model.attach(pin)
        model.showNotes()
        XCTAssertTrue(model.review.showingDraft)
        XCTAssertEqual(model.visibleEditID, current.edit.id)
        XCTAssertEqual(model.review.pending, 2)
        XCTAssertTrue(model.review.canDecide(current))
        model.layout = .chat
        XCTAssertNil(model.visibleEditID)
        model.showChanges()
        XCTAssertFalse(model.review.showingDraft)
        XCTAssertEqual(model.visibleEditID, current.edit.id)
        XCTAssertEqual(model.annotations.map(\.id), [pin.id])
        model.showEdits(previous.edit)
        try await waitFor { model.review.canDecide(previous) }
        model.reveal(pin)
        try await waitFor { model.review.canDecide(current) }
        XCTAssertEqual(model.review.focusLine, line.id)
        XCTAssertNil(model.editor)
        model.remove(pin)
        model.review.requested("test-alternative", revising: current.edit)
        XCTAssertEqual(model.review.current, current.edit)
        XCTAssertEqual(model.review.pending, 2)
        let revision = model.diskRevision
        await model.decide(previous, approve: true)
        XCTAssertEqual(model.diskRevision, revision)
        let otherConnection = ReviewedEdit(session: current.session, edit: current.edit, diff: current.diff,
                                           connection: UUID(), base: current.base)
        XCTAssertFalse(model.review.canDecide(otherConnection))
        await model.decide(otherConnection, approve: true)
        XCTAssertEqual(model.diskRevision, revision)
        XCTAssertNil(model.review.issue)
        XCTAssertTrue(model.review.canDecide(current))
        let request = try XCTUnwrap(model.transcript.messages.last { $0.kind == "user" })
        await model.linkEdits(request)
        XCTAssertEqual(model.review.linkedEdits(for: request.sequence), [current.edit])
        await model.decide(current, approve: false)
        XCTAssertEqual(model.review.current?.state, .rejected)
        XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), "h1 { margin: 0; }\n")
        let rejected = try XCTUnwrap(model.review.current)
        XCTAssertEqual(model.review.linkedEdits(for: request.sequence), [rejected])
        model.showNotes()
        model.showEdits()
        XCTAssertEqual(model.review.current, previous.edit)
        model.showEdits(rejected)
        XCTAssertEqual(model.review.current, rejected)
        model.review.requested("revision", revising: rejected)
        XCTAssertEqual(model.review.current, rejected)
        XCTAssertEqual(model.review.nextPending, previous.edit)
        XCTAssertFalse(model.review.canDecide(previous))
        model.showEdits()
        try await waitFor { model.review.canDecide(previous) }
        XCTAssertNil(model.review.nextPending)
        model.review.requested("new", revising: nil)
        XCTAssertNil(model.review.current)
        XCTAssertNil(model.review.displayed)
        XCTAssertFalse(model.review.canDecide(previous))
        model.showEdits(previous.edit)
        try await waitFor { model.review.canDecide(previous) }
        await model.decide(previous, approve: true)
        XCTAssertEqual(model.review.current?.state, .applied)
        XCTAssertTrue(try String(contentsOf: file, encoding: .utf8).contains("translate: 10px 12px;"))
        let applied = try XCTUnwrap(model.review.current)
        await model.linkPreview(for: applied)
        let firstRequest = try XCTUnwrap(model.transcript.messages.first { $0.kind == "user" })
        XCTAssertEqual(model.review.linkedEdits(for: firstRequest.sequence), [applied])
        XCTAssertEqual(model.review.linkedEdits(for: request.sequence), [rejected])
        let target = try XCTUnwrap(model.previewTab(for: applied))
        XCTAssertEqual(target.id, sourceTab.id)
        model.tabs.showPreview(target.id)
        XCTAssertEqual(model.tabs.active.id, sourceTab.id)
        model.tabs.close(sourceTab)
        XCTAssertNil(model.previewTab(for: applied))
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
    func testOfflineProposalRequiresExactlyOneWebMove() throws {
        _ = NSApplication.shared
        let model = DesktopModel()
        defer { model.tabs.shutDown() }
        let size = CGSize(width: 400, height: 300)
        let selected = try XCTUnwrap(SurfaceSelection(tag: "p", geometry: [20, 20, 40, 40, 400, 300],
                                                       viewport: size, offset: .zero))
        let region = try XCTUnwrap(SurfaceSelection(region: selected.bounds, viewport: size, sourceSize: size))
        let moved = selected.nudged(by: CGSize(width: 0, height: -8))
        func note(_ selection: SurfaceSelection) -> Annotation {
            Annotation(tabID: UUID(), surfaceID: UUID(), selection: selection, origin: nil)
        }
        for selection in [selected, region, moved.resize(corner: 2, by: CGSize(width: 5, height: 5))] {
            model.annotations = [note(selection)]
            XCTAssertNotNil(model.proposalIssue)
            XCTAssertThrowsError(try ReviewRequest.offlineMove(message: "", path: "a.css", selector: "p",
                                                                selection: selection))
        }
        model.annotations = [note(moved), note(moved)]
        XCTAssertNotNil(model.proposalIssue)
        model.annotations.removeLast()
        XCTAssertNil(model.proposalIssue)
    }

    @MainActor
    func testPreviewIgnoresAmbiguousOrReplacedPagesAndKeepsAddressDrafts() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        let selection = try XCTUnwrap(SurfaceSelection(tag: "p", geometry: [0, 0, 40, 40, 400, 300],
                                                       viewport: CGSize(width: 400, height: 300), offset: .zero))
        tabs.newBrowser()
        guard case .browser(let first) = tabs.active.content else { return XCTFail() }
        XCTAssertEqual(tabs.onlyBrowserTab?.id, tabs.active.id)
        let firstNote = first.annotation(tabID: tabs.active.id, selection: selection)
        let second = tabs.newBrowser()
        XCTAssertNil(tabs.onlyBrowserTab)
        let source = tabs.active
        let note = second.annotation(tabID: source.id, selection: selection)
        tabs.rememberPreview("mixed", annotations: [firstNote, note])
        XCTAssertNil(tabs.previewTab(for: "mixed"))
        second.picking = false
        tabs.rememberPreview("same", annotations: [note, note])
        XCTAssertEqual(tabs.previewTab(for: "same")?.id, source.id)
        let comment = Annotation(tabID: tabs.active.id, control: "Review site.css")
        tabs.rememberPreview("revision", annotations: [comment], revising: "same")
        XCTAssertEqual(tabs.previewTab(for: "revision")?.id, source.id)
        tabs.rememberPreview("ambiguous", annotations: [firstNote, note], revising: "same")
        XCTAssertNil(tabs.previewTab(for: "ambiguous"))
        tabs.rememberPreview("different", annotations: [firstNote], revising: "same")
        XCTAssertEqual(tabs.previewTab(for: "different")?.id, firstNote.tabID)
        tabs.show(.changes)
        second.address = "localhost:48732/in-progress"
        tabs.showPreview(source.id)
        XCTAssertEqual(tabs.active.id, source.id)
        XCTAssertEqual(second.address, "localhost:48732/in-progress")
        XCTAssertFalse(second.webView.isLoading)
        second.webView(second.webView, didStartProvisionalNavigation: nil)
        XCTAssertNil(tabs.previewTab(for: "same"))
        XCTAssertNil(tabs.previewTab(for: "revision"))
        tabs.rememberPreview("late", annotations: [comment], revising: "same")
        XCTAssertNil(tabs.previewTab(for: "late"))
        tabs.rememberPreview("old", annotations: [note])
        XCTAssertNil(tabs.previewTab(for: "old"))
        tabs.close(source)
        XCTAssertEqual(tabs.onlyBrowserTab?.id, firstNote.tabID)
        XCTAssertNil(tabs.previewTab(for: "same"))
    }

    @MainActor
    func testReopenAddressDraftWithoutSubmittingIt() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        for text in ["localhost:48732/draft", "https://example.invalid/path?q=test#anchor", "partial text", ""] {
            let original = tabs.newBrowser()
            original.address = text
            tabs.close(tabs.active)
            tabs.reopen()
            guard case .browser(let restored) = tabs.active.content else { return XCTFail() }
            XCTAssertFalse(original === restored)
            XCTAssertEqual(restored.address, text)
            XCTAssertNil(restored.webView.url)
            XCTAssertFalse(restored.webView.isLoading)
            XCTAssertNil(restored.issue)
            XCTAssertFalse(tabs.canReopen)
        }
    }

    @MainActor
    func testOnlyTheRequestedFilePreviewCanTakeALineSelectionOnce() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        let first = URL(fileURLWithPath: "/tmp/first.md")
        let second = URL(fileURLWithPath: "/tmp/second.md")
        tabs.showFile(first, lines: 2...4)
        let original = tabs.active
        tabs.show(.files(second))
        XCTAssertNil(tabs.lineRequest)
        tabs.select(original)
        XCTAssertNil(tabs.lineRequest)
        tabs.showFile(first, lines: 5...5)
        tabs.close(original)
        XCTAssertNil(tabs.lineRequest)

        tabs.showFile(first, lines: 2...4)
        let replacement = tabs.active.id
        XCTAssertNotEqual(replacement, original.id)
        XCTAssertNil(tabs.takeLines(for: original.id, file: first))
        XCTAssertNil(tabs.takeLines(for: replacement, file: second))
        let request = try XCTUnwrap(tabs.lineRequest)
        XCTAssertEqual(tabs.takeLines(for: replacement, file: first), 2...4)
        XCTAssertNil(tabs.takeLines(for: replacement, file: first))
        tabs.showFile(first, lines: 2...4)
        XCTAssertNotEqual(tabs.lineRequest?.id, request.id)
        tabs.showFile(first, lines: nil)
        XCTAssertNil(tabs.lineRequest)
    }

    @MainActor
    func testEarlierSummariesAreScopedByFolderAndKeepVisitOrder() {
        let visits = ["/one/Ridge", "/two/Ridge", "/one/Ridge"].enumerated().map { index, path in
            EarlierChat(id: String(index), path: path, name: "Ridge", title: "Test", pending: 0, lines: [])
        }
        let folder = URL(fileURLWithPath: "/one/Ridge", isDirectory: true)
        XCTAssertEqual(ConversationChanges.visits(visits, project: folder).map(\.id), ["0", "2"])
        XCTAssertTrue(ConversationChanges.visits(visits, project: nil).isEmpty)
    }

    @MainActor
    func testComparisonSurvivesReviewButDoesNotFollowAnotherPage() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        let browser = tabs.newBrowser()
        let tab = tabs.active
        browser.webView.frame = CGRect(x: 0, y: 0, width: 400, height: 300)
        browser.webView.loadHTMLString("<h1>First</h1>", baseURL: nil)
        try await waitFor { browser.pageLoaded }
        browser.captureComparison()
        try await waitFor { browser.comparison != nil }
        tabs.show(.changes)
        tabs.select(tab)
        XCTAssertNotNil(browser.comparison)
        browser.webView(browser.webView, didStartProvisionalNavigation: nil)
        XCTAssertNil(browser.comparison)
    }

    @MainActor
    func testReopenedPreviewIsBoundToOneLocalPageAndProject() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        let root = URL(fileURLWithPath: "/tmp")
        let browser = tabs.newBrowser()
        let url = try XCTUnwrap(URL(string: "http://127.0.0.1:38007/page"))
        browser.webView.loadHTMLString("<p>Test</p>", baseURL: url)
        try await waitFor { browser.pageLoaded }
        browser.rememberPreview("request", notes: [])
        let saved = tabs.savedTabs(root: root)
        XCTAssertEqual(saved.first?.linkedPreview, true)
        tabs.restore(saved, root: root)
        guard case .browser(let reopened) = tabs.active.content else { return XCTFail() }
        XCTAssertNil(reopened.webView.url)
        XCTAssertTrue(reopened.previewRequests.isEmpty)
        XCTAssertEqual(reopened.localPreview, url)
        reopened.webView.loadHTMLString("<p>Test</p>", baseURL: url)
        try await waitFor { reopened.pageLoaded }
        tabs.refreshProjectPreview(origin: nil, notes: [Annotation(tabID: tabs.active.id, control: "Draft")])
        XCTAssertNotNil(reopened.refreshNotice)
        reopened.webView.loadHTMLString("<p>Other</p>", baseURL: url.appendingPathComponent("other"))
        try await waitFor { reopened.pageLoaded && reopened.localPreview == nil }
        XCTAssertNil(reopened.refreshNotice)
        reopened.restorePreview("https://example.org")
        XCTAssertNil(reopened.localPreview)
        reopened.restorePreview(url.absoluteString + "?key=private")
        XCTAssertNil(reopened.localPreview)
        reopened.restorePreview(url.absoluteString)
        tabs.leaveProject()
        XCTAssertNil(reopened.localPreview)
    }

    @MainActor
    func testClosingTemporaryTabReturnsToLastUsedTool() throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        tabs.newBrowser()
        let page = tabs.active
        tabs.show(.files(nil))
        let file = tabs.active
        tabs.show(.changes)
        let changes = tabs.active
        tabs.select(page)
        tabs.select(changes)
        tabs.reorder(file.id, to: changes.id)
        tabs.close(changes)
        XCTAssertEqual(tabs.active.id, page.id)
        tabs.close(page)
        XCTAssertEqual(tabs.active.id, file.id)
    }

    @MainActor
    func testReorderReopenAndRestoreWithoutNavigation() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        tabs.newBrowser()
        let browser = tabs.active
        tabs.show(.files(nil))
        tabs.show(.changes)
        guard case .browser(let web) = browser.content else { return XCTFail() }
        web.width = .phone
        web.zoom = 125
        tabs.returnToPicker = true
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
        let snapshot = try JSONEncoder().encode(tabs.savedTabs(root: root))
        XCTAssertFalse(String(decoding: snapshot, as: UTF8.self).contains("secret"))
        tabs.restore(try JSONDecoder().decode([SavedTab].self, from: snapshot), root: root)
        XCTAssertTrue(tabs.returnToPicker)
        tabs.restore([entry], root: root)
        guard case .browser(let restored) = tabs.active.content else { return XCTFail() }
        XCTAssertEqual(restored.width, .phone)
        XCTAssertEqual(restored.zoom, 125)
        XCTAssertNil(restored.webView.url)
        XCTAssertFalse(tabs.returnToPicker)
    }
}

extension WorkspaceTabsTests {
    @MainActor
    func testLiveDragPreservesOriginalCoordinatesAcrossRepickUndoAndRetarget() async throws {
        _ = NSApplication.shared
        let browser = BrowserModel(store: .nonPersistent())
        defer { browser.close() }
        let size = CGSize(width: 600, height: 400)
        browser.webView.frame = CGRect(origin: .zero, size: size)
        browser.webView.loadHTMLString("""
            <!doctype html><h1 style="position:absolute;top:100px;margin:0">Heading</h1><p>Other</p>
            """, baseURL: nil)
        try await waitFor { browser.pageLoaded }
        browser.picking = true
        browser.locate("select", value: "h1")
        try await waitFor { browser.history.current?.tag == "h1" }
        let target = try XCTUnwrap(browser.history.current)
        let moved = target.nudged(by: CGSize(width: 0, height: -20))
        func assertTop(_ expected: Int, line: UInt = #line) async throws {
            let top = try await browser.webView.evaluateJavaScript("document.querySelector('h1').getBoundingClientRect().top")
            XCTAssertEqual(top as? Int, expected, line: line)
        }

        browser.previewDrag(moved)
        try await assertTop(80)
        XCTAssertEqual(browser.history.current, target)
        browser.previewDrag(nil)
        try await assertTop(100)
        browser.nudge(CGSize(width: 0, height: -20))
        try await assertTop(80)
        let point = CGPoint(x: 25, y: 90)
        var picked: SurfaceSelection?
        browser.tool = .comment
        browser.pick(start: point, delta: .zero, in: size) { picked = $0 }
        try await waitFor { picked != nil }
        XCTAssertEqual(picked, moved)
        XCTAssertEqual(picked?.sourceFrame.minY, 100)
        let pin = browser.annotation(tabID: UUID(), selection: moved)
        func pinCenter() -> CGFloat? {
            AnnotationPin.layout([pin], on: browser.surfaceID, size: size,
                                 selected: browser.history.current).first?.center.y
        }
        XCTAssertEqual(pinCenter(), 80 - 22)
        browser.undo()
        try await assertTop(100)
        browser.redo()
        try await assertTop(80)
        browser.locate("select", value: "p")
        try await waitFor { browser.history.current?.tag == "p" }
        try await assertTop(80)
        XCTAssertEqual(pinCenter(), 80 - 22)
        browser.undo()
        XCTAssertEqual(browser.layout?.tag, "h1")
        try await assertTop(80)
        XCTAssertEqual(pinCenter(), 80 - 22)
        browser.picking = false
        try await assertTop(100)
        XCTAssertNil(browser.layout)
        XCTAssertNil(browser.issue)
    }

    func testPinLayoutKeepsComposerNumbersAndSeparatesSharedCorners() throws {
        let size = CGSize(width: 600, height: 400)
        let frame = CGRect(x: 350, y: 80, width: 250, height: 60)
        let region = try XCTUnwrap(SurfaceSelection(region: frame, viewport: size, sourceSize: size))
        let surface = UUID()
        let tab = UUID()
        let notes = [UUID(), surface, surface].map {
            Annotation(tabID: tab, surfaceID: $0, selection: region, origin: nil)
        }
        let pins = AnnotationPin.layout(notes, on: surface, size: size, selected: region)
        XCTAssertEqual(pins.map(\.number), [2, 3])
        XCTAssertEqual(pins.map(\.center.x), [586, 556])
    }

    @MainActor
    func testRepeatedPageShortcutReturnsToTheSameLivePage() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        let browser = tabs.newBrowser()
        let tab = tabs.active
        defer { tabs.close(tab) }
        let url = try XCTUnwrap(URL(string: "http://localhost:3000"))
        browser.webView.loadHTMLString("<h1>Heading</h1>", baseURL: url)
        try await waitFor { browser.pageLoaded }
        let count = tabs.items.count
        let page = browser.pageID
        XCTAssertTrue(tabs.showsPage(url, in: tab))
        browser.address += "other"
        XCTAssertFalse(tabs.showsPage(url, in: tab))
        browser.address = try XCTUnwrap(browser.webView.url?.absoluteString)
        tabs.openPage(url)
        XCTAssertEqual(tabs.active.id, tab.id)
        tabs.show(.changes)
        XCTAssertFalse(tabs.showsPage(url, in: tabs.active))
        tabs.openPage(url)
        XCTAssertEqual(tabs.active.id, tab.id)
        XCTAssertEqual(browser.pageID, page)
        XCTAssertEqual(tabs.items.count, count + 1, "Only the Changes tab was added")
        for suffix in ["/?q=test", "/#title", "/other", "/%2F"] {
            let other = try XCTUnwrap(URL(string: url.absoluteString + suffix))
            XCTAssertFalse(tabs.showsPage(other, in: tab))
            XCTAssertNotEqual(WorkspaceTabs.pageAddress(url), WorkspaceTabs.pageAddress(other))
        }
    }

    @MainActor
    func testPageShortcutPreservesAnUnsubmittedAddress() throws {
        let tabs = WorkspaceTabs()
        let first = tabs.newBrowser()
        let count = tabs.items.count
        let url = try XCTUnwrap(URL(string: "http://localhost:3000/"))
        first.address = "unfinished address"
        tabs.openPage(url)
        XCTAssertEqual(first.address, "unfinished address")
        XCTAssertEqual(tabs.items.count, count + 1)
        let second = tabs.newBrowser()
        // The restored page includes WebKit's root slash, the chat shortcut does not.
        second.address = url.absoluteString
        let shortcut = try XCTUnwrap(URL(string: "http://localhost:3000"))
        tabs.openPage(shortcut)
        XCTAssertEqual(second.address, shortcut.absoluteString)
        XCTAssertEqual(tabs.items.count, count + 2)
    }

    @MainActor
    func testReturningFromChangesKeepsPreviewAndRejectsReplacementNode() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        let browser = tabs.newBrowser()
        let source = tabs.active
        defer { tabs.close(source) }
        browser.webView.frame = CGRect(x: 0, y: 0, width: 600, height: 400)
        browser.webView.loadHTMLString("""
            <!doctype html><h1 style="position:absolute;top:100px;margin:0">Heading</h1>
            """, baseURL: nil)
        try await waitFor { browser.pageLoaded }
        browser.picking = true
        browser.locate("select", value: "h1")
        try await waitFor { browser.history.current != nil }
        browser.nudge(CGSize(width: 0, height: -20))
        let surface = browser.surfaceID
        tabs.show(.changes)
        tabs.select(source)
        let script = "document.querySelector('h1').getBoundingClientRect().top"
        let top = try await browser.webView.evaluateJavaScript(script)
        XCTAssertEqual(top as? Int, 80)
        XCTAssertEqual(browser.surfaceID, surface)
        XCTAssertTrue(browser.previewing)
        _ = try await browser.webView.evaluateJavaScript("const h = document.querySelector('h1'); h.replaceWith(h.cloneNode(true))")
        browser.nudge(CGSize(width: 0, height: -10))
        try await waitFor { browser.issue != nil }
        let original = try await browser.webView.evaluateJavaScript(script)
        XCTAssertEqual(original as? Int, 100)
        XCTAssertFalse(browser.previewing)
    }

    @MainActor
    func testFollowupMoveStartsAtAlreadyAppliedTranslation() async throws {
        _ = NSApplication.shared
        let browser = BrowserModel(store: .nonPersistent())
        defer { browser.close() }
        browser.webView.frame = CGRect(x: 0, y: 0, width: 727, height: 735)
        browser.webView.loadHTMLString("""
            <!doctype html><h1 style="position:absolute;top:254px;margin:0;translate:0 -20px">Heading</h1>
            """, baseURL: nil)
        try await waitFor { browser.pageLoaded }
        browser.picking = true
        browser.locate("select", value: "h1")
        try await waitFor { browser.history.current != nil }
        XCTAssertEqual(browser.history.current?.sourceFrame.minY, 234)
        browser.nudge(CGSize(width: 0, height: 8))
        let script = "document.querySelector('h1').getBoundingClientRect().top"
        let top = try await browser.webView.evaluateJavaScript(script)
        XCTAssertEqual(top as? Int, 242)
        browser.undo()
        let reset = try await browser.webView.evaluateJavaScript(script)
        XCTAssertEqual(reset as? Int, 234)
    }

    @MainActor
    func testResizeKeepsOppositeCornerFixedInCenteredFlexLayout() async throws {
        _ = NSApplication.shared
        let browser = BrowserModel(store: .nonPersistent())
        defer { browser.close() }
        browser.webView.frame = CGRect(x: 0, y: 0, width: 600, height: 400)
        browser.webView.loadHTMLString("""
            <!doctype html><main style="display:flex;justify-content:center;align-items:center;height:300px">
            <h1 style="width:200px;height:60px;margin:0">Heading</h1></main>
            """, baseURL: nil)
        try await waitFor { browser.pageLoaded }
        browser.picking = true
        browser.locate("select", value: "h1")
        try await waitFor { browser.history.current != nil }
        let target = try XCTUnwrap(browser.history.current)
        let resized = target.resize(corner: 3, by: CGSize(width: 40, height: 20))
        browser.history.record(resized)
        let script = "((r) => [r.x, r.y, r.width, r.height])(document.querySelector('h1').getBoundingClientRect())"
        let frame = try await browser.webView.evaluateJavaScript(script) as? [NSNumber]
        XCTAssertEqual(frame?.map(\.intValue), [200, 128, 240, 80])
        browser.undo()
        let original = try await browser.webView.evaluateJavaScript(script) as? [NSNumber]
        XCTAssertEqual(original?.map(\.intValue), [200, 128, 200, 60])
    }

    @MainActor
    func testWebSelectionChipIsLocalUntilAttached() async throws {
        _ = NSApplication.shared
        let model = DesktopModel(server: URL(fileURLWithPath: "/unused"))
        model.revealWorkspace()
        let browser = model.tabs.newBrowser()
        defer { browser.close() }
        browser.picking = true
        let size = CGSize(width: 600, height: 400)
        let box = CGRect(x: 10, y: 10, width: 100, height: 40)
        let region = try XCTUnwrap(SurfaceSelection(region: box, viewport: size, sourceSize: size))
        model.draft = "Existing draft"
        browser.history.record(region)
        let chip = try XCTUnwrap(model.pendingWebSelection)
        XCTAssertTrue(model.annotations.isEmpty)
        XCTAssertEqual(model.message, model.draft)
        model.annotations = [chip]
        XCTAssertNil(model.pendingWebSelection)
        XCTAssertTrue(model.message.contains(chip.context))
        XCTAssertEqual(model.attachedNote(on: browser.surfaceID, for: region)?.id, chip.id)
        XCTAssertNil(model.attachedNote(on: UUID(), for: region))
        browser.picking = false
        XCTAssertNil(model.pendingWebSelection)
        XCTAssertEqual(model.annotations.first?.selection, region)
    }

    @MainActor
    func testLastReaderClosesWithItsWorkspaceWithoutWaitingForViewObservers() {
        _ = NSApplication.shared
        let model = DesktopModel(server: URL(fileURLWithPath: "/unused"))
        defer { model.tabs.shutDown() }
        model.draft = "Keep my place"
        model.tabs.show(.reading(ReadingLocation(1, block: 12)))
        let first = model.tabs.active
        model.tabs.show(.reading(ReadingLocation(2)))
        model.layout = .split

        model.requestClose(first)
        XCTAssertEqual(model.layout, .split)
        XCTAssertEqual(model.tabs.items.count, 1)
        model.runCommand(.close)
        XCTAssertTrue(model.tabs.items.isEmpty)
        XCTAssertEqual(model.layout, .chat)
        XCTAssertEqual(model.draft, "Keep my place")

        model.toggleWorkspace()
        model.requestClose(first)
        XCTAssertEqual(model.layout, .split, "A stale close must not dismiss a new workspace picker")
        XCTAssertNotNil(model.workspacePicker)
    }

    @MainActor
    func testEmptyWorkspaceOpensClosableLauncherWithoutChangingDraft() throws {
        _ = NSApplication.shared
        let model = DesktopModel(server: URL(fileURLWithPath: "/unused"))
        defer { model.tabs.shutDown() }
        model.draft = "Keep my place"
        model.runCommand(.workspace)
        XCTAssertEqual(model.layout, .split)
        XCTAssertTrue(model.tabs.items.isEmpty)
        XCTAssertEqual(model.workspaceTools, TerminalSession.available ? [.browser, .terminal, .appWindow] : [.browser, .appWindow])
        XCTAssertFalse(DesktopCommand.expand.info(model).enabled)
        let picker = try XCTUnwrap(model.workspacePicker)
        model.runCommand(.workspace)
        XCTAssertNil(model.workspacePicker)
        picker.finish(nil, in: model)
        XCTAssertEqual(model.layout, .chat)
        XCTAssertEqual(model.draft, "Keep my place")

        model.toggleWorkspace()
        let current = try XCTUnwrap(model.workspacePicker)
        model.workspacePicker = nil
        current.finish(.browser, in: model)
        XCTAssertEqual(model.layout, .split)
        let page = try XCTUnwrap(model.commandBrowser)
        page.address = "localhost:3000/draft"
        model.runCommand(.workspace)
        XCTAssertNil(model.workspacePicker)
        XCTAssertEqual(model.layout, .chat)
        model.runCommand(.workspace)
        XCTAssertTrue(page === model.commandBrowser)
        XCTAssertEqual(model.commandBrowser?.address, "localhost:3000/draft")
        XCTAssertEqual(model.draft, "Keep my place")

        // A late dismissal cannot open a tool over a different conversation.
        picker.finish(.appWindow, in: model)
        XCTAssertEqual(model.tabs.items.count, 1)
    }

    @MainActor
    func testPanelModesRestoreSidebarPreferenceAndKeepTheSameTab() {
        let model = DesktopModel(server: URL(fileURLWithPath: "/unused"))
        defer { model.tabs.shutDown() }
        XCTAssertEqual(model.layout, .chat)
        XCTAssertTrue(model.tabs.items.isEmpty)
        model.newBrowser()
        let tab = model.tabs.active.id
        XCTAssertTrue(model.showsSidebar)
        model.toggleSidebar()
        model.toggleWorkspace()
        XCTAssertEqual(model.layout, .chat)
        XCTAssertFalse(model.showsSidebar)
        model.toggleWorkspace()
        model.toggleWorkspaceFocus()
        XCTAssertEqual(model.layout, .workspace)
        model.toggleWorkspaceFocus()
        XCTAssertEqual(model.layout, .split)
        XCTAssertFalse(model.showsSidebar)
        model.toggleWorkspaceFocus()
        model.toggleSidebar()
        XCTAssertTrue(model.showsSidebar)
        XCTAssertEqual(model.layout, .split)
        XCTAssertEqual(model.tabs.active.id, tab)
    }

    @MainActor
    func testWebInspectorAndDraftStayBoundToTheSelectedNode() async throws {
        _ = NSApplication.shared
        let browser = BrowserModel(store: .nonPersistent())
        defer { browser.close() }
        let size = CGSize(width: 600, height: 400)
        browser.webView.frame = CGRect(origin: .zero, size: size)
        browser.webView.loadHTMLString("""
            <!doctype html><style>*{margin:0}h1{font:24px Georgia;color:#123456}</style>
            <h1>Local title</h1><a href="/">Explore trails</a>
            """, baseURL: nil)
        try await waitFor { browser.pageLoaded }
        browser.picking = true
        let start = CGPoint(x: 60, y: 15)
        browser.highlight(start, in: size)
        try await waitFor { browser.hover?.tag == "h1" }
        XCTAssertEqual(browser.hoverAppearance?.color, "#123456")
        XCTAssertEqual(browser.hoverAppearance?.size, "24px")
        XCTAssertNil(browser.hover?.localLabel)
        XCTAssertNil(browser.history.current)
        browser.endHover()
        XCTAssertNil(browser.hoverAppearance)
        var moved: SurfaceSelection?
        browser.pick(start: start, delta: .zero, in: size, onMove: { moved = $0 }, comment: { _ in XCTFail() })
        try await waitFor { browser.history.current != nil }
        XCTAssertNil(moved)
        XCTAssertEqual(browser.layout?.appearance.family, "Georgia")
        browser.pick(start: start, delta: CGSize(width: 0, height: 11), in: size,
                     onMove: { moved = $0 }, comment: { _ in XCTFail() })
        let heading = try XCTUnwrap(moved)
        let pin = browser.annotation(tabID: UUID(), selection: heading)
        let editor = WebNoteDraft(pin, editingText: true)
        editor.value = "Revised title"
        let revision = try XCTUnwrap(editor.proposal(for: heading))
        XCTAssertEqual(revision.id, pin.id)
        XCTAssertEqual(revision.selection?.sourceOffset.height, 11)
        XCTAssertTrue(revision.text.contains("Revised title"))
        XCTAssertFalse(revision.text.contains("Local title"))
        XCTAssertFalse(revision.text.contains("#123456"))
        XCTAssertNil(browser.history.current?.replacementText)
        let comment = WebNoteDraft(revision, editingText: false)
        comment.value = "Keep this position."
        let noted = try XCTUnwrap(comment.proposal(for: XCTUnwrap(revision.selection)))
        XCTAssertEqual(noted.selection?.replacementText, editor.value)
        XCTAssertEqual(noted.note, comment.value)
        browser.locate("select", value: "a")
        try await waitFor { browser.history.current?.tag == "a" }
        XCTAssertNil(editor.proposal(for: try XCTUnwrap(browser.history.current)))
        browser.noteEditor = editor
        browser.dismissNote()
        XCTAssertNil(browser.noteEditor)
        browser.openNote(pin, editingText: false)
        XCTAssertEqual(browser.noteEditor?.value, "")
        browser.openNote(pin, editingText: true)
        XCTAssertEqual(browser.noteEditor?.value, "Revised title")
        browser.dismissNote()
        browser.picking = false
        XCTAssertNil(browser.noteEditor)
        browser.openNote(pin, editingText: true)
        XCTAssertNotEqual(browser.noteEditor?.value, "Revised title")
        browser.noteEditor = nil
        XCTAssertNil(browser.noteEditor)
    }

    func testEditorAvoidsSelectedElementAndPreviewControls() {
        let viewport = CGSize(width: 375, height: 650)
        let target = CGRect(x: 240, y: 420, width: 130, height: 40)
        let toolbar = CGRect(x: 40, y: 564, width: 290, height: 50)
        let size = CGSize(width: 284, height: 140)
        let origin = AnnotationPlacement.origin(for: size, near: target, in: viewport,
                                                 avoiding: [toolbar], neighbors: [], below: true)
        let card = CGRect(origin: origin, size: size)
        XCTAssertTrue(CGRect(origin: .zero, size: viewport).contains(card))
        XCTAssertFalse(target.intersects(card))
        XCTAssertFalse(toolbar.intersects(card))
    }

    @MainActor
    func testReflowPreservesSelectionEditsAndUndoOnlyForTheOriginalNodes() async throws {
        _ = NSApplication.shared
        let browser = BrowserModel(store: .nonPersistent())
        defer { browser.close() }
        let web = browser.webView
        web.frame = CGRect(x: 0, y: 0, width: 600, height: 400)
        web.loadHTMLString("""
            <!doctype html><style>body {text-align:center} a {display:inline-block}</style>
            <h1>Title</h1><a class="cta" href="/">Explore trails</a>
            """, baseURL: nil)
        try await waitFor { browser.pageLoaded }
        browser.picking = true
        browser.locate("select", value: "h1")
        try await waitFor { browser.history.current?.tag == "h1" }
        browser.nudge(CGSize(width: 0, height: 10))
        browser.locate("select", value: ".cta")
        try await waitFor { browser.history.current?.tag == "a" }
        let link = try XCTUnwrap(browser.history.current)
        let edited = link.replacingText(with: "Find your hike")
        browser.history.record(edited)
        try await waitFor { browser.renderedFrames.count == 2 }
        let surface = browser.surfaceID
        var pin = browser.annotation(tabID: UUID(), selection: edited)
        pin.note = "Label only"
        browser.placementChanged = { pin.updatePlacement($0) }
        // SwiftUI announces expansion while the web process still has the old bounds.
        browser.sizeChanged(CGSize(width: 1000, height: 400))
        let priorWidth = try await web.evaluateJavaScript("innerWidth")
        XCTAssertEqual(priorWidth as? Int, 600)
        web.frame.size.width = 1000
        try await waitFor { browser.history.current?.viewport.width == 1000 || browser.surfaceID != surface }
        let updated = try XCTUnwrap(browser.history.current)
        XCTAssertEqual(updated.sourceFrame.midX, 500, accuracy: 1)
        XCTAssertEqual(updated.replacementText, "Find your hike")
        XCTAssertEqual(updated.webTargetID, link.webTargetID)
        XCTAssertEqual(pin.selection, updated)
        XCTAssertTrue(pin.text.contains("1000 × 400"))
        XCTAssertFalse(pin.text.contains("Explore trails"))
        XCTAssertEqual(pin.note, "Label only")
        browser.history.undo()
        XCTAssertEqual(browser.history.current, updated.original)
        XCTAssertEqual(browser.history.placements.values.first?.sourceOffset.height, 10)
        browser.history.redo()
        XCTAssertEqual(browser.history.current, updated)
        _ = try await web.evaluateJavaScript("const a = document.querySelector('a'); a.replaceWith(a.cloneNode(true))")
        web.frame.size.width = 800
        browser.sizeChanged(web.bounds.size)
        try await waitFor { browser.surfaceID != surface || browser.history.current == nil }
        XCTAssertNil(browser.history.current)
        XCTAssertEqual(pin.selection, updated)
        XCTAssertEqual(browser.history.placements.count, 1)
        XCTAssertEqual(browser.history.placements.values.first?.sourceOffset.height, 10)
        XCTAssertFalse(browser.layouts.contains { $0.id == link.webTargetID })
    }

    @MainActor
    func testTextPreviewsPreserveNodesMovesAndPageUpdates() async throws {
        _ = NSApplication.shared
        let browser = BrowserModel(store: .nonPersistent())
        defer { browser.close() }
        browser.webView.frame = CGRect(x: 0, y: 0, width: 600, height: 400)
        browser.webView.loadHTMLString("""
            <!doctype html><h1>Private title</h1>
            <a href="/unused" style="display:inline-block">Link</a>
            <button><strong>Nested</strong></button>
            <p contenteditable>Private draft</p><input type="password" value="sensitive">
            """, baseURL: nil)
        try await waitFor { browser.pageLoaded }
        browser.picking = true
        func select(_ tag: String) async throws -> SurfaceSelection {
            browser.locate("select", value: tag)
            try await waitFor { browser.history.current?.tag == tag }
            return try XCTUnwrap(browser.history.current)
        }
        func read(_ selector: String) async throws -> String? {
            try await browser.webView.evaluateJavaScript("document.querySelector('\(selector)').textContent") as? String
        }
        for tag in ["input", "p", "button"] {
            let item = try await select(tag)
            XCTAssertNil(item.editableText)
            XCTAssertEqual(item.replacingText(with: "Changed"), item)
        }
        let heading = try await select("h1")
        let proposed = heading.replacingText(with: "A <b>new</b> title").nudged(by: CGSize(width: 0, height: 8))
        browser.history.record(proposed)
        let pin = browser.annotation(tabID: UUID(), selection: proposed)
        XCTAssertEqual(pin.targetTitle, "Heading · Private title")
        XCTAssertFalse(pin.text.contains("Private title"))
        XCTAssertTrue(pin.text.contains("Replacement text: "))
        XCTAssertTrue(pin.text.contains("Proposed offset (0, 8)"))
        XCTAssertNil(ReviewRequest.offlineOffset(proposed))
        let rendered = try await read("h1")
        XCTAssertEqual(rendered, proposed.replacementText)
        let markup = try await browser.webView.evaluateJavaScript("document.querySelector('h1').childElementCount")
        XCTAssertEqual(markup as? Int, 0)
        let link = try await select("a")
        browser.history.record(link.replacingText(with: "A much longer link"))
        try await waitFor { browser.renderedFrames.count == 2 }
        let width = try XCTUnwrap(browser.renderedFrames[try XCTUnwrap(link.webTargetID)]?.width)
        XCTAssertGreaterThan(width, link.bounds.width)
        let repicked = try await select("h1")
        XCTAssertEqual(repicked, proposed)
        browser.undo()
        browser.undo()
        let original = try await read("a")
        XCTAssertEqual(original, "Link")
        browser.redo()
        let restored = try await read("a")
        XCTAssertEqual(restored, "A much longer link")
        _ = try await browser.webView.evaluateJavaScript("document.querySelector('h1').firstChild.data = 'Page update'")
        browser.picking = false
        let finalTitle = try await read("h1")
        let finalLink = try await read("a")
        XCTAssertEqual(finalTitle, "Page update")
        XCTAssertEqual(finalLink, "Link")
    }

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
            <p>\(String(repeating: "a", count: 63))𐐀 more text</p>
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
        browser.locate("select", value: "p")
        try await waitFor { browser.history.current?.tag == "p" }
        let paragraph = try XCTUnwrap(browser.history.current)
        XCTAssertEqual(paragraph.localLabel, String(repeating: "a", count: 63) + "…")
        XCTAssertFalse(browser.annotation(tabID: UUID(), selection: paragraph).text.contains("aaa"))
    }
}

extension WorkspaceTabsTests {
    @MainActor
    func testDisconnectRetainsDraftAcrossFailedRetryAndSidebarReconnect() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching rexy-server executable.")
        }
        _ = NSApplication.shared
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = root.appendingPathComponent("Sample")
        try files.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let model = DesktopModel(server: URL(fileURLWithPath: path), sessionsDirectory: root.appendingPathComponent("state"))
        model.openProject(project, offline: true)
        try await waitFor { !model.connecting }
        do {
            try await exerciseReconnect(model, project: project)
        } catch {
            await model.workspace?.close()
            throw error
        }
        await model.workspace?.close()
    }

    @MainActor
    private func exerciseReconnect(_ model: DesktopModel, project: URL) async throws {
        let first = try XCTUnwrap(model.sessionID)
        XCTAssertFalse(model.hasUnsentWork)
        model.attach(Annotation(tabID: model.tabs.active.id, control: "AXButton"))
        XCTAssertTrue(model.hasUnsentWork)
        let second = UUID().uuidString
        model.select(second)
        try await waitFor { !model.connecting }
        XCTAssertTrue(model.hasUnsentWork, "A background annotation must protect quit")
        let delegate = DesktopDelegate()
        delegate.model = model
        delegate.presentAlert = { _ in
            XCTFail("Attached notes are saved automatically")
            return .alertFirstButtonReturn
        }
        XCTAssertEqual(delegate.applicationShouldTerminate(NSApp), .terminateNow)
        model.editor = Annotation(tabID: model.tabs.active.id, control: "Unfinished")
        delegate.presentAlert = { alert in
            XCTAssertEqual(alert.buttons.map(\.title), ["Cancel", "Discard and Quit"])
            return .alertFirstButtonReturn
        }
        XCTAssertEqual(delegate.applicationShouldTerminate(NSApp), .terminateCancel)
        model.editor = nil
        XCTAssertTrue(model.annotations.isEmpty)
        model.newBrowser()
        let tab = model.tabs.active.id
        let oversized = String(repeating: "界", count: 1366)
        model.draft = oversized
        model.send()
        XCTAssertNotNil(model.error)
        XCTAssertFalse(model.sending)
        XCTAssertEqual(model.draft, oversized)
        model.error = nil
        model.draft = "Recover this"
        model.attach(Annotation(tabID: tab, control: "AXGroup"))
        let message = model.message
        delegate.presentAlert = { _ in .alertSecondButtonReturn }
        XCTAssertEqual(delegate.applicationShouldTerminate(NSApp), .terminateNow)
        model.layout = .workspace
        await model.workspace?.close()
        try await waitFor { model.disconnected }
        XCTAssertEqual(model.layout, .split)
        XCTAssertEqual(model.sessionID, second)
        model.send()
        XCTAssertFalse(model.sending)
        XCTAssertEqual(model.message, message)

        let moved = project.appendingPathExtension("moved")
        try FileManager.default.moveItem(at: project, to: moved)
        model.reconnect()
        try await waitFor { !model.connecting }
        XCTAssertTrue(model.disconnected)
        XCTAssertEqual(model.message, message)
        try FileManager.default.moveItem(at: moved, to: project)

        model.openHistory(project, id: second)
        try await waitFor { !model.connecting }
        XCTAssertFalse(model.disconnected)
        XCTAssertEqual(model.sessionID, second)
        XCTAssertEqual(model.tabs.active.id, tab)
        XCTAssertEqual(model.message, message)
        let recovered = try XCTUnwrap(model.workspace)
        let page = try await recovered.events(second, after: 0)
        XCTAssertFalse(page.events.contains { $0.kind == "user" })
        model.send()
        // The send receipt confirms admission. The transcript event arrives asynchronously.
        try await waitFor { !model.sending && model.transcript.messages.contains { $0.kind == "user" } }
        let sent = try await recovered.events(second, after: 0)
        XCTAssertEqual(sent.events.filter { $0.kind == "user" }.compactMap(\.text), [message])
        model.select(first)
        try await waitFor { !model.connecting }
        XCTAssertEqual(model.annotations.map(\.context), ["AXButton"])
        model.annotations.removeAll()
        XCTAssertFalse(model.hasUnsentWork)
        delegate.presentAlert = { _ in
            XCTFail("No drafts remain")
            return .alertFirstButtonReturn
        }
        XCTAssertEqual(delegate.applicationShouldTerminate(NSApp), .terminateNow)
    }

    @MainActor
    private func namedSetup(_ server: URL, root: URL) async throws -> DesktopModel.Setup {
        let profile = try ProviderProfile(provider: .openai, config: root.appendingPathComponent("config"),
                                          apiKey: "secret-fixture", name: "Team")
        try await profile.configure(binary: server, model: "fixture-model")
        return DesktopModel.Setup(profile: profile, selected: "fixture-model",
                                  models: [ProviderModel(id: "fixture-model", label: "Fixture")])
    }

    @MainActor
    func testReviewSetupRemainsBoundToNamedConnection() throws {
        _ = NSApplication.shared
        let model = DesktopModel()
        defer { model.tabs.shutDown() }
        let project = FileManager.default.temporaryDirectory
        let target = PendingReview(project: project.path, connection: "openai-team-one",
                                   offline: false, session: UUID().uuidString)
        model.setupProvider(for: project, review: target)
        XCTAssertEqual(model.preferredProvider, .openai)
        XCTAssertEqual(model.reviewTarget?.connectionName, "team-one")
        XCTAssertTrue(model.reviewLabel(target).contains("OpenAI · team-one"))
        model.showingProviders = false
        model.finishSetup()
        XCTAssertNil(model.reviewTarget)
        XCTAssertNil(model.sessionID)

        model.setupProvider(for: project, review: target)
        let wrong = try ProviderProfile(provider: .openai, config: project, apiKey: "fixture", name: "Team-Two")
        model.pendingProfile = DesktopModel.Setup(profile: wrong, selected: "fixture", models: [])
        model.showingProviders = false
        model.finishSetup()
        XCTAssertFalse(model.connecting)
        XCTAssertTrue(model.error?.contains("team-one") == true)
        XCTAssertNil(model.reviewTarget)
        XCTAssertNil(model.pendingProfile)
    }

    @MainActor
    func testConnectingFirstDraftKeepsOtherUnsentChatsWithoutSubmittingThem() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(suite)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: root)
        }
        let binary = URL(fileURLWithPath: path)
        let setup = try await namedSetup(binary, root: root)
        let model = DesktopModel(server: binary, sessionsDirectory: root.appendingPathComponent("Sessions"),
                                 historyDefaults: defaults)
        model.newChat()
        try await waitFor { !model.connecting }
        let chats = try XCTUnwrap(model.root)
        model.draft = "Green trail map"
        model.newBrowser()
        let tab = model.tabs.active.id
        model.newChat()
        try await waitFor { !model.connecting }
        model.draft = "Route summary"
        model.setupProvider(for: chats)
        model.pendingProfile = setup
        model.showingProviders = false
        model.finishSetup()
        try await waitFor { !model.connecting }
        XCTAssertEqual(model.activeConnection, "openai-team")
        XCTAssertEqual(model.draft, "Route summary")
        XCTAssertTrue(model.transcript.messages.isEmpty)
        let rows = try XCTUnwrap(model.projects[chats.path]?.visible(search: "", archive: false))
        XCTAssertEqual(rows.count, 2)
        let other = try XCTUnwrap(rows.first { $0.id != model.sessionID })
        XCTAssertNotNil(model.draftMatch(other.id, term: "trail map"))
        XCTAssertFalse(model.sessions.contains { $0.id == other.id })
        model.openHistory(chats, id: other.id)
        try await waitFor { !model.connecting }
        XCTAssertEqual(model.draft, "Green trail map")
        XCTAssertEqual(model.tabs.active.id, tab)
        XCTAssertTrue(model.transcript.messages.isEmpty)
        XCTAssertFalse(model.review.enabled)
        await model.workspace?.close()
        model.tabs.shutDown()
    }

    @MainActor
    func testSwitchingConnectionsKeepsDraftAndTabWithTheirOriginalProvider() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching rexy-server executable.")
        }
        _ = NSApplication.shared
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = root.appendingPathComponent("Sample")
        try files.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let server = URL(fileURLWithPath: path)
        let setup = try await namedSetup(server, root: root)
        let model = DesktopModel(server: server, sessionsDirectory: root.appendingPathComponent("Sessions"))
        model.openProject(project, offline: true)
        do {
            try await waitFor { !model.connecting }
            let id = try XCTUnwrap(model.sessionID)
            let tab = model.tabs.active.id
            let note = Annotation(tabID: tab, control: "Local note")
            model.draft = "Offline only"
            model.attach(note)
            model.openProject(project, offline: false, setup: setup, requested: id)
            try await waitFor { !model.connecting }
            XCTAssertEqual(model.activeConnection, "openai-team")
            XCTAssertEqual(model.sessionID, id)
            XCTAssertTrue(model.message.isEmpty)
            XCTAssertNotEqual(model.tabs.active.id, tab)
            XCTAssertTrue(model.hasUnsentWork)
            XCTAssertFalse(model.confirmDiscard(quitting: true, present: { _ in .alertFirstButtonReturn }))
            model.draft = "Provider only"
            model.openProject(project, offline: true)
            try await waitFor { !model.connecting }
            XCTAssertTrue(model.offline)
            XCTAssertEqual(model.sessionID, id)
            XCTAssertEqual(model.draft, "Offline only")
            XCTAssertEqual(model.annotations.map(\.id), [note.id])
            XCTAssertEqual(model.tabs.active.id, tab)
            model.openProject(project, offline: false, setup: setup)
            try await waitFor { !model.connecting }
            XCTAssertEqual(model.message, "Provider only")
            XCTAssertTrue(model.annotations.isEmpty)
        } catch {
            await model.workspace?.close()
            throw error
        }
        await model.workspace?.close()
    }

    @MainActor
    func testManagedSwitchKeepsChatAndOfflineHistoryDoesNotSend() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        _ = NSApplication.shared
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(suite)
        let project = root.appendingPathComponent("Sample", isDirectory: true)
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        defer {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: root)
        }
        let server = URL(fileURLWithPath: path)
        let first = try await namedSetup(server, root: root)
        let second = try ProviderProfile(provider: .openai, config: root.appendingPathComponent("other"),
                                         apiKey: "fixture", name: "Other")
        try await second.configure(binary: server, model: "another-model")
        let model = DesktopModel(server: server, sessionsDirectory: root.appendingPathComponent("Sessions"),
                                 historyDefaults: defaults)
        model.openProject(project, offline: false, setup: first)
        try await waitFor { !model.connecting }
        let id = try XCTUnwrap(model.sessionID)
        let tab = model.tabs.active.id
        model.draft = "Keep this local"
        let note = Annotation(tabID: tab, control: "Local note")
        model.attach(note)
        model.setupProvider(for: model.root)
        model.showingProviders = false
        model.finishSetup()
        XCTAssertFalse(model.connecting)
        model.setupProvider(for: model.root)
        model.pendingProfile = .init(profile: second, selected: "another-model", models: [])
        model.showingProviders = false
        model.finishSetup()
        try await waitFor { !model.connecting }
        XCTAssertNil(model.error)
        XCTAssertEqual(model.activeConnection, "openai-other")
        XCTAssertEqual(model.connectionKey, "openai-team")
        XCTAssertEqual(model.catalog?.choices.current, "another-model")
        XCTAssertEqual(model.sessionID, id)
        XCTAssertEqual(model.tabs.active.id, tab)
        XCTAssertEqual(model.annotations.map(\.id), [note.id])
        XCTAssertEqual(model.draft, "Keep this local")
        let url = try XCTUnwrap(model.root)
        let history = try XCTUnwrap(model.projects[url.path])
        XCTAssertEqual(history.providerSlot(for: id), second.connection)
        XCTAssertEqual(history.providerSlot(for: "different"), first.profile.connection)
        defaults.set(first.profile.connection, forKey: "desktop.defaultConnection")
        XCTAssertEqual(model.desiredSlot(in: history, for: UUID().uuidString), first.profile.connection)
        XCTAssertEqual(model.desiredSlot(in: history, for: id), second.connection)
        let roundTrip = try JSONDecoder().decode(ProjectHistory.self, from: JSONEncoder().encode(history))
        XCTAssertEqual(roundTrip.providerSlot(for: id), second.connection)
        await model.workspace?.close()
        try await waitFor { model.disconnected }
        model.openUsingConnection(url, requested: id)
        try await waitFor { !model.connecting }
        XCTAssertEqual(model.historyRecovery?.slot, second.connection)
        XCTAssertTrue(model.historyRecovery?.reason.contains("No API key") == true)
        XCTAssertNil(model.workspace)
        XCTAssertTrue(model.disconnected)
        XCTAssertFalse(model.showingProviders)
        XCTAssertEqual(model.sessionID, id)
        XCTAssertEqual(model.draft, "Keep this local")
        XCTAssertEqual(model.annotations.map(\.id), [note.id])
        XCTAssertEqual(model.projects[url.path], history)
        model.reconnect()
        XCTAssertTrue(model.showingProviders)
        XCTAssertEqual(model.connectionName(for: .openai), "other")
        model.pendingProfile = first
        model.showingProviders = false
        model.finishSetup()
        try await waitFor { !model.connecting }
        XCTAssertFalse(model.disconnected)
        XCTAssertEqual(model.activeConnection, "openai-team")
        XCTAssertEqual(model.sessionID, id)
        XCTAssertEqual(model.draft, "Keep this local")
        XCTAssertTrue(model.transcript.messages.isEmpty)
        await model.workspace?.close()
    }

    @MainActor
    func testReconnectKeepsNamedProviderWithoutInference() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching rexy-server executable.")
        }
        _ = NSApplication.shared
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = root.appendingPathComponent("Sample")
        try files.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let server = URL(fileURLWithPath: path)
        let setup = try await namedSetup(server, root: root)
        let model = DesktopModel(server: server, sessionsDirectory: root.appendingPathComponent("Sessions"))
        model.openProject(project, offline: false, setup: setup)
        do {
            try await waitFor { !model.connecting }
            let id = try XCTUnwrap(model.sessionID)
            model.draft = "Keep this local"
            await model.workspace?.close()
            try await waitFor { model.disconnected }
            model.reconnect()
            try await waitFor { !model.connecting }
            XCTAssertFalse(model.disconnected)
            XCTAssertFalse(model.offline)
            XCTAssertEqual(model.activeConnection, "openai-team")
            XCTAssertEqual(model.catalog?.choices.current, "fixture-model")
            XCTAssertEqual(model.modelOptions.map(\.id), ["fixture-model"])
            XCTAssertEqual(model.sessionID, id)
            XCTAssertEqual(model.draft, "Keep this local")
            model.suggestActions = true
            model.draft = String(repeating: "A", count: 3800)
            var note = Annotation(tabID: model.tabs.active.id, file: project.appendingPathComponent("hero.css"),
                                  path: "hero.css")
            let estimate = model.projectedBytes(for: note)
            XCTAssertGreaterThan(estimate, 4096)
            model.attach(note)
            XCTAssertEqual(estimate, model.message.trimmingCharacters(in: .whitespacesAndNewlines).utf8.count)
            note.note = "Revised"
            let revised = model.projectedBytes(for: note)
            model.attach(note)
            XCTAssertEqual(model.annotations.count, 1)
            XCTAssertEqual(revised, model.message.trimmingCharacters(in: .whitespacesAndNewlines).utf8.count)
            XCTAssertNil(model.proposalIssue)
            let recovered = try XCTUnwrap(model.workspace)
            let page = try await recovered.events(id, after: 0)
            XCTAssertFalse(page.events.contains { $0.kind == "user" })
        } catch {
            await model.workspace?.close()
            throw error
        }
        await model.workspace?.close()
    }
}

extension WorkspaceTabsTests {
    @MainActor
    func testOtherChatCannotSwitchBranchesUntilReviewIsResolved() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching rexy-server executable.")
        }
        _ = NSApplication.shared
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = root.appendingPathComponent("Site")
        try files.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let css = project.appendingPathComponent("site.css")
        try Data("button {}\n".utf8).write(to: css)
        _ = try await GitProject.git(project, ["init", "-b", "main"])
        _ = try await GitProject.git(project, ["add", "site.css"])
        _ = try await GitProject.git(project, ["-c", "user.name=Tester", "-c", "user.email=test@example.invalid",
                                               "-c", "commit.gpgsign=false", "commit", "-m", "fixture"])
        _ = try await GitProject.git(project, ["branch", "alternate"])
        let model = DesktopModel(server: URL(fileURLWithPath: path), sessionsDirectory: root.appendingPathComponent("Sessions"))
        model.openProject(project, offline: true)
        try await waitFor { !model.connecting && model.pendingInWorktree == false }
        do {
            try await exerciseBranchGuard(model, project: project)
        } catch {
            await model.workspace?.close()
            throw error
        }
        await model.workspace?.close()
    }

    @MainActor
    private func exerciseBranchGuard(_ model: DesktopModel, project: URL) async throws {
        let first = try XCTUnwrap(model.sessionID)
        let second = UUID().uuidString
        let proposal = try Prompt(#":review-css {"path":"site.css","selector":"button","x":0,"y":-28}"# + "\n\nMove up")
        model.send(proposal: proposal)
        try await waitFor { !model.sending && model.review.pending == 1 && model.pendingInWorktree == true }
        model.select(second)
        try await waitFor { !model.connecting && model.pendingInWorktree != nil }
        XCTAssertEqual(model.review.pending, 0)
        XCTAssertEqual(model.pendingInWorktree, true)
        model.switchBranch("alternate")
        try await waitFor { !model.connecting }
        let unchanged = try await GitProject.read(project)
        XCTAssertEqual(unchanged.branch, "main")

        let sameHistory = try XCTUnwrap(model.pendingReviews?.first)
        XCTAssertEqual(sameHistory.session, first)
        XCTAssertTrue(model.reviewLabel(sameHistory).contains("Offline"))
        model.draft = "Keep this draft in the second chat"
        model.openPendingReview(sameHistory)
        try await waitFor { !model.connecting && model.review.displayed != nil }
        XCTAssertEqual(model.sessionID, first)
        XCTAssertEqual(model.review.section, .edits)
        guard case .changes = model.tabs.active.content else { return XCTFail("Expected proposal tab") }
        let pending = try XCTUnwrap(model.review.displayed)
        await model.decide(pending, approve: false)
        XCTAssertEqual(model.review.current?.state, .rejected)
        model.select(second)
        try await waitFor { !model.connecting && model.pendingInWorktree == false }
        XCTAssertEqual(model.draft, "Keep this draft in the second chat")
        model.draft = ""
        model.switchBranch("alternate")
        try await waitFor { !model.connecting }
        XCTAssertNil(model.error)
        let changed = try await GitProject.read(project)
        XCTAssertEqual(changed.branch, "alternate")
        XCTAssertTrue(changed.changed.isEmpty)

        model.send(proposal: proposal)
        // A pending edit can arrive before generation finishes. Match the
        // provider picker's readiness check before changing connections.
        try await waitFor { model.canSwitchProvider && model.review.pending == 1 }
        let setup = try await namedSetup(model.serverURL(), root: project.deletingLastPathComponent())
        model.openProject(project, offline: false, setup: setup)
        XCTAssertTrue(model.connecting, model.error ?? "Provider switch did not start")
        try await waitFor { !model.connecting && model.pendingInWorktree != nil }
        XCTAssertEqual(model.activeConnection, "openai-team")
        XCTAssertEqual(model.review.pending, 0)
        XCTAssertEqual(model.pendingInWorktree, true)
        XCTAssertFalse(model.projects[project.path]?.rows.contains { $0.id == second } ?? true)

        let hidden = try XCTUnwrap(model.pendingReviews?.first)
        XCTAssertTrue(model.reviewLabel(hidden).contains("Offline"))
        XCTAssertTrue(model.reviewLabel(hidden).contains(second.prefix(8)))
        _ = try await GitProject.git(project, ["switch", "main"])
        model.openPendingReview(hidden)
        try await waitFor { !model.connecting && model.review.displayed != nil }
        XCTAssertTrue(model.offline)
        XCTAssertEqual(model.sessionID, second)
        guard case .changes = model.tabs.active.content else { return XCTFail("Expected proposal tab") }
        let stale = try XCTUnwrap(model.review.displayed)
        XCTAssertEqual(stale.base, .checkoutChanged)
        XCTAssertEqual(model.review.status(stale.edit), "Out of date")
        XCTAssertFalse(model.review.canDecide(stale))
        XCTAssertTrue(model.review.canDecide(stale, approve: false))
        await model.decide(stale, approve: true)
        XCTAssertEqual(model.review.current?.state, .pending)
        _ = try await GitProject.git(project, ["switch", "alternate"])
        model.showEdits(stale.edit)
        try await waitFor { model.review.displayed?.base == .current }
        let checked = try XCTUnwrap(model.review.displayed)
        XCTAssertTrue(model.review.canDecide(checked))
        XCTAssertNil(model.review.warning(checked.edit))
        // A checkout switch after inspection still has to fail at decision time.
        _ = try await GitProject.git(project, ["switch", "main"])
        await model.decide(checked, approve: true)
        XCTAssertEqual(model.review.current?.state, .stale)
        XCTAssertTrue(model.review.current?.detail?.contains("Git") == true)
        XCTAssertEqual(try String(contentsOf: project.appendingPathComponent("site.css"), encoding: .utf8), "button {}\n")
    }
}

extension WorkspaceTabsTests {
    @MainActor
    func testChatPermissionsAndAppliedEditsSurviveSwitching() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching rexy-server executable.")
        }
        _ = NSApplication.shared
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = root.appendingPathComponent("Site")
        try files.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let state = root.appendingPathComponent("state")
        let server = try await Workspace.connect(binary: URL(fileURLWithPath: path), root: project,
                                                 state: state, offline: true)
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(sessionsDirectory: state, historyDefaults: defaults)
        defer { model.tabs.shutDown() }
        await model.resume(server, root: project)
        do {
            let session = try XCTUnwrap(model.sessionID)
            XCTAssertEqual(model.review.access, .readOnly)
            let draft = #":edit {"path":"title.txt","content":"One","preview":false}"#
            model.draft = draft
            let focus = model.composerRequest
            model.changeAccess(.editFiles)
            try await waitFor { !model.busy && model.review.access == .editFiles }
            XCTAssertNotEqual(model.composerRequest, focus)
            XCTAssertEqual(model.draft, draft)
            let revision = model.diskRevision
            model.send()
            try await waitFor { model.review.diff != nil && !model.busy && !model.generating }
            XCTAssertEqual(try String(contentsOf: project.appendingPathComponent("title.txt"), encoding: .utf8), "One")
            XCTAssertEqual(model.review.current?.state, .applied)
            XCTAssertNotEqual(model.diskRevision, revision)
            XCTAssertFalse(model.proposing)
            XCTAssertTrue(model.tabs.items.isEmpty)
            let next = UUID().uuidString
            model.select(next)
            try await waitFor { model.sessionID == next && !model.busy }
            XCTAssertEqual(model.review.access, .readOnly, "A new chat must not inherit another chat’s edit permission")
            model.setNewChatAccess(.editFiles, in: root)
            XCTAssertEqual(model.newChatAccess, .readOnly)
            model.setNewChatAccess(.review, in: try XCTUnwrap(model.root))
            XCTAssertEqual(model.newChatAccess, .review)
            XCTAssertEqual(model.review.access, .readOnly)
            let third = UUID().uuidString
            model.select(third)
            try await waitFor { model.sessionID == third && !model.busy }
            XCTAssertEqual(model.review.access, .review)
            model.changeAccess(.editFiles)
            try await waitFor { model.review.access == .editFiles && !model.busy }
            XCTAssertEqual(model.newChatAccess, .review)
            model.select(next)
            try await waitFor { model.sessionID == next && !model.busy }
            let prior = try await server.earlierChanges(session)
            XCTAssertEqual(prior.first?.path, "title.txt")
            XCTAssertEqual(model.sessionID, next)
            XCTAssertEqual(model.review.access, .readOnly)
            model.select(session)
            try await waitFor { model.sessionID == session && model.review.diff != nil }
            XCTAssertEqual(model.review.access, .editFiles)
            XCTAssertEqual(model.review.section, .edits)
            let applied = try XCTUnwrap(model.review.current)
            model.showChanges()
            XCTAssertEqual(model.review.section, .summary)
            let changes = try await server.changes(session)
            XCTAssertEqual(changes.first?.status, "created")
            model.undoEdit(UndoTarget(edit: applied))
            try await waitFor { !model.busy && model.review.pending == 1 && model.review.displayed?.edit.state == .pending }
            XCTAssertEqual(model.review.section, .edits)
            XCTAssertEqual(model.review.status(applied), "Applied")
            let deletion = try XCTUnwrap(model.review.displayed)
            XCTAssertEqual(deletion.edit.undoOf, applied.id)
            await model.decide(deletion, approve: true)
            XCTAssertEqual(model.review.status(applied), "Undone")
            XCTAssertFalse(files.fileExists(atPath: project.appendingPathComponent("title.txt").path))
            model.undoEdit(UndoTarget(edit: model.review.reversal(of: applied).target))
            try await waitFor { !model.busy && model.review.items.count == 3 }
            XCTAssertEqual(model.review.status(applied), "Applied")
            XCTAssertEqual(try String(contentsOf: project.appendingPathComponent("title.txt"), encoding: .utf8), "One")
            model.changeAccess(.readOnly)
            try await waitFor { model.review.access == .readOnly && !model.busy }
            XCTAssertFalse(model.canUndoEdit)
            XCTAssertEqual(model.review.current?.state, .applied)
        } catch {
            await server.close()
            throw error
        }
        await server.close()
    }
}

extension WorkspaceTabsTests {
    @MainActor
    private func delayedServer(in root: URL) throws -> URL {
        guard ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] != nil else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        _ = NSApplication.shared
        let delayed = root.appendingPathComponent("delayed")
        try """
        #!/bin/sh
        exec "$REXY_TEST_SERVER" "$@" --offline-delay-ms 2500
        """.write(to: delayed, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: delayed.path)
        return delayed
    }

    @MainActor
    func testQueueSurvivesDisconnectAndPauseWithoutSendingTheDraft() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = root.appendingPathComponent("Test")
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(server: try delayedServer(in: root), sessionsDirectory: root.appendingPathComponent("state"),
                                 historyDefaults: defaults)
        model.openProject(project, offline: true)
        try await waitFor { !model.connecting }
        model.draft = "Start"
        model.send()
        try await waitFor { !model.busy && model.generating }
        model.draft = "Cancel this"
        model.send(delivery: .later)
        try await waitFor { !model.busy && model.waiting.contains { $0.deferred == true } }
        let cancelled = try XCTUnwrap(model.waiting.first)
        try await model.reviseWaiting(cancelled, text: nil)
        model.draft = "Follow up once"
        model.send(delivery: .later)
        try await waitFor { !model.busy && model.waiting.contains { $0.text == "Follow up once" } }
        model.draft = "Keep this private"
        XCTAssertEqual(PaletteRow.rows(model, query: "stop").first?.id, .pause)
        XCTAssertEqual(PaletteRow.rows(model, query: "steer").first?.id, .compose)
        model.runCommand(.pause)
        try await waitFor { model.paused }
        XCTAssertEqual(PaletteRow.rows(model, query: "").first?.id, .resume)
        await model.workspace?.close()
        try await waitFor { model.disconnected }
        XCTAssertEqual(PaletteRow.rows(model, query: "").first?.id, .reconnect)
        model.runCommand(.reconnect)
        try await waitFor { !model.connecting && model.paused && !model.waiting.isEmpty }
        XCTAssertEqual(model.waiting.map(\.text), ["Follow up once"])
        model.runCommand(.resume)
        try await waitFor { !model.busy && !model.paused && !model.generating && model.waiting.isEmpty }
        XCTAssertEqual(model.draft, "Keep this private")
        XCTAssertEqual(model.transcript.messages.filter { $0.kind == "user" }.compactMap(\.text),
                       ["Start", "Follow up once"])
        XCTAssertEqual(model.transcript.messages.filter { $0.kind == "assistant" }.count, 2)
        await model.workspace?.close()
    }

    @MainActor
    func testBackgroundServersQueueAndIsolationAcrossMatchingSessionIDs() async throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let first = root.appendingPathComponent("Birch", isDirectory: true)
        let second = root.appendingPathComponent("Cedar", isDirectory: true)
        try files.createDirectory(at: first, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        try files.createDirectory(at: second, withIntermediateDirectories: true)
        let delayed = try delayedServer(in: root)
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(server: delayed, sessionsDirectory: root.appendingPathComponent("state"),
                                 historyDefaults: defaults)
        model.openProject(first, offline: true, requested: "shared")
        try await waitFor { !model.connecting }
        let server = try XCTUnwrap(model.workspace)
        let birch = try XCTUnwrap(model.activeChat)
        model.draft = "First question"
        model.send()
        try await waitFor { !model.busy && model.generating }
        model.draft = "Original check"
        model.send(delivery: .later)
        try await waitFor { !model.busy && model.waiting.contains { $0.deferred == true } }
        let original = try XCTUnwrap(model.waiting.first)
        try await model.reviseWaiting(original, text: "Revised check")
        XCTAssertEqual(model.waiting.first?.text, "Revised check")
        model.draft = "Birch draft"
        model.openProject(second, offline: true, requested: "shared")
        try await waitFor { !model.connecting }
        let cedar = try XCTUnwrap(model.activeChat)
        XCTAssertNotEqual(birch, cedar)
        XCTAssertEqual(model.status(birch), .running)
        XCTAssertTrue(model.draft.isEmpty)
        model.draft = "Other question"
        model.send()
        try await waitFor { !model.busy && model.generating }
        model.draft = "Cedar draft"
        model.openProject(first, offline: true, requested: "shared")
        try await waitFor { !model.connecting }
        XCTAssertTrue(model.workspace === server)
        XCTAssertEqual(model.draft, "Birch draft")
        XCTAssertEqual(model.status(cedar), .running)
        try await waitFor { model.status(cedar) == .finished && !model.generating && model.waiting.isEmpty }
        XCTAssertEqual(model.transcript.messages.filter { $0.kind == "user" }.compactMap(\.text),
                       ["First question", "Revised check"])
        XCTAssertTrue(model.backgroundServers.isEmpty)
        XCTAssertTrue(model.monitors.isEmpty)
        XCTAssertEqual(model.projects[cedar.url.path]?.isUnread(cedar.id, connection: cedar.connection), true)
        model.openProject(second, offline: true, requested: "shared")
        try await waitFor { !model.connecting && !model.transcript.messages.isEmpty }
        XCTAssertEqual(model.draft, "Cedar draft")
        XCTAssertEqual(model.transcript.messages.filter { $0.kind == "user" }.compactMap(\.text), ["Other question"])
        await model.workspace?.close()
    }
}
