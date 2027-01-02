#if canImport(SwiftTerm)
import AppKit
import SwiftTerm
import XCTest
@testable import RexyClient
@testable import RexyDesktop

@MainActor
final class TerminalTests: XCTestCase {
    private func waitFor(_ condition: () -> Bool) async throws {
        let clock = ContinuousClock()
        let deadline = clock.now + .seconds(10)
        while !condition() {
            if clock.now >= deadline { throw ClientError("Timed out waiting for the local shell") }
            try await Task.sleep(for: .milliseconds(40))
        }
    }

    func testCleanExitAndEOFReturnToExplicitWorkspace() async throws {
        _ = NSApplication.shared
        for input in ["exit\r", "\u{4}"] {
            let model = DesktopModel(historyDefaults: UserDefaults(suiteName: UUID().uuidString)!)
            model.toggleWorkspace()
            let picker = try XCTUnwrap(model.workspacePicker)
            model.workspacePicker = nil
            model.layout = .chat
            picker.finish(.terminal, in: model)
            let session = try XCTUnwrap(model.tabs.activeTerminal)
            session.start(executable: "/bin/sh")
            defer { session.stop() }
            let view = try XCTUnwrap(session.view)
            // Login scripts can print output before the shell reads input. Wait
            // for a successful command so bare exit and EOF inherit status zero.
            view.send(txt: "printf 'ready_%d\\n' 42\r")
            try await waitFor { session.snapshot(selection: false)?.contains("ready_42") == true }
            view.send(txt: input)
            try await waitFor { model.tabs.items.isEmpty }
            model.finishWorkspaceClose()
            XCTAssertNotNil(model.workspacePicker)
            XCTAssertEqual(model.layout, .split)
            model.runCommand(.close)
            XCTAssertNil(model.workspacePicker)
            XCTAssertEqual(model.layout, .chat)
        }
    }

    func testBareExitAfterFailureFromFocusedTerminal() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        tabs.newTerminal(in: FileManager.default.temporaryDirectory)
        let session = try XCTUnwrap(tabs.activeTerminal)
        session.start(executable: "/bin/sh")
        defer { session.stop() }
        let view = try XCTUnwrap(session.view)
        let window = NSWindow(contentRect: view.bounds, styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = view
        window.makeKeyAndOrderFront(nil)
        defer { window.orderOut(nil); window.contentView = nil }
        try await waitFor { window.firstResponder === view }
        view.send(txt: "printf 'ready_%d\\n' 42; false\r")
        try await waitFor { session.snapshot(selection: false)?.contains("ready_42") == true }
        for (text, key) in zip(["e", "x", "i", "t", "\r"], [14, 7, 34, 17, 36]) {
            let event = try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [],
                timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                context: nil, characters: text, charactersIgnoringModifiers: text,
                isARepeat: false, keyCode: UInt16(key)))
            NSApp.sendEvent(event)
        }
        try await waitFor { tabs.items.isEmpty }
    }

    func testNamedTerminalFindsOnlyTheSelectedScrollbackText() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        let folder = FileManager.default.temporaryDirectory
        tabs.newTerminal(in: folder)
        let shell = try XCTUnwrap(tabs.activeTerminal)
        shell.start(executable: "/bin/sh")
        shell.rename("  Build\nlogs ")
        XCTAssertEqual(tabs.active.title, "Build logs")
        let view = try XCTUnwrap(shell.view)
        view.send(txt: "printf 'HIT_%s\\n' 319; echo PRIVATE; printf 'HIT_%s\\n' 319; seq 1 80; echo DONE_QA\r")
        try await waitFor { shell.snapshot(selection: false)?.contains("80\nDONE_QA") == true }
        XCTAssertFalse(shell.snapshot(selection: false)?.contains("HIT_319") == true)
        shell.finding = true
        shell.query = "HIT_319"
        shell.find(reset: true)
        let first = shell.matchStatus
        shell.find()
        XCTAssertNotEqual(first, shell.matchStatus)
        shell.find(previous: true)
        XCTAssertEqual(shell.matchStatus, first)
        XCTAssertEqual(shell.snapshot(selection: true), "HIT_319")
        tabs.newTerminal(in: folder)
        XCTAssertEqual(tabs.activeTerminal?.query, "")
        XCTAssertTrue(tabs.savedTabs(root: folder).isEmpty)
        tabs.close(tabs.active)
        XCTAssertTrue(tabs.activeTerminal === shell)
        XCTAssertEqual(shell.query, "HIT_319")
        shell.closeFind()
        XCTAssertEqual(shell.query, "")
        XCTAssertTrue(shell.snapshot(selection: true)?.isEmpty ?? true)
        shell.rename("")
        XCTAssertEqual(shell.title, "Terminal")
    }

    func testInteractiveShellStartsInProjectAndRetainsExitOutputUntilRestart() async throws {
        _ = NSApplication.shared
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("shell " + UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        // A rendered pwd can wrap mid-path. Verify the directory by reading
        // a unique fixture through a relative path, even in a narrow terminal.
        let marker = String(UUID().uuidString.prefix(12))
        try Data((marker + "\n").utf8).write(to: folder.appendingPathComponent("marker.txt"))
        let terminal = TerminalSession(title: "Terminal", directory: folder)
        defer { terminal.stop() }
        terminal.start(executable: "/bin/sh")
        let view = try XCTUnwrap(terminal.view)
        XCTAssertNil(view.terminalDelegate?.clipboardRead(source: view))
        view.setFrameSize(NSSize(width: 256, height: 400))
        view.send(txt: "cat ./marker.txt; test -t 0 && printf 'PTY_%d\\n' 319; exit 7\r")
        try await waitFor { terminal.result != nil }
        XCTAssertEqual(terminal.result, "Exited with status 7")
        let output = try XCTUnwrap(terminal.snapshot(selection: false))
        XCTAssertTrue(output.contains(marker))
        XCTAssertTrue(output.contains("PTY_319"))
        terminal.start(executable: "/bin/sh")
        XCTAssertFalse(view === terminal.view)
        XCTAssertNil(terminal.result)
        XCTAssertFalse(terminal.snapshot(selection: false)?.contains("PTY_319") == true)
        let pid = try XCTUnwrap(terminal.view?.process.shellPid)
        XCTAssertGreaterThan(pid, 0)
        terminal.stop()
        try await waitFor { kill(pid, 0) != 0 && errno == ESRCH }
        terminal.start(executable: "/bin/sh")
        XCTAssertNil(terminal.view)
    }

    func testForegroundJobIsDetectedAndCloseReleasesThePTY() async throws {
        _ = NSApplication.shared
        let tabs = WorkspaceTabs()
        defer { tabs.shutDown() }
        tabs.newTerminal(in: FileManager.default.temporaryDirectory)
        let session = try XCTUnwrap(tabs.activeTerminal)
        session.start(executable: "/bin/sh")
        let pid = try XCTUnwrap(session.view?.process.shellPid)
        XCTAssertGreaterThan(pid, 0)
        session.view?.setFrameSize(NSSize(width: 825, height: 525))
        let size = try XCTUnwrap(session.view?.terminalStateSnapshot().dimensions)
        session.view?.send(txt: "stty size; /bin/sleep 30\r")
        try await waitFor { session.hasForegroundJob }
        try await waitFor {
            session.snapshot(selection: false)?.contains("\(size.rows) \(size.cols)") == true
        }
        let processGroup = try XCTUnwrap(foregroundGroup(session))
        XCTAssertGreaterThan(processGroup, 0)
        XCTAssertNotEqual(pid, processGroup)
        tabs.close(tabs.active)
        try await waitFor { kill(pid, 0) != 0 && errno == ESRCH }
        try await waitFor { kill(-processGroup, 0) != 0 && errno == ESRCH }
    }

    private func foregroundGroup(_ session: TerminalSession) -> pid_t? {
        guard let process = session.view?.process,
              case .success(let fd?) = process.duplicatePrimaryDescriptor() else { return nil }
        defer { Darwin.close(fd) }
        return tcgetpgrp(fd)
    }

    func testTabsDoNotReviveShellOrCarryItToAnotherProject() throws {
        _ = NSApplication.shared
        let model = DesktopModel()
        let tabs = model.tabs
        defer { tabs.shutDown() }
        let home = FileManager.default.homeDirectoryForCurrentUser
        XCTAssertTrue(model.workspaceTools.contains(.terminal))
        model.runCommand(.terminal)
        let first = try XCTUnwrap(tabs.activeTerminal)
        XCTAssertEqual(first.directory, home)
        model.runCommand(.terminal)
        let second = try XCTUnwrap(tabs.activeTerminal)
        XCTAssertNotEqual(first.title, second.title)
        tabs.cycle(-1)
        XCTAssertTrue(tabs.activeTerminal === first)
        XCTAssertTrue(tabs.savedTabs(root: home).isEmpty)
        tabs.closeToRight(of: tabs.active)
        XCTAssertTrue(second.stopped)
        XCTAssertFalse(first.stopped)
        XCTAssertFalse(tabs.canReopen)
        tabs.leaveProject()
        XCTAssertTrue(first.stopped)
        XCTAssertTrue(tabs.items.isEmpty)
    }

    func testSelectionMenuValidatesAndKeepsTheOriginalText() async throws {
        _ = NSApplication.shared
        let terminal = TerminalSession(title: "Terminal", directory: FileManager.default.temporaryDirectory)
        defer { terminal.stop() }
        terminal.start(executable: "/bin/sh")
        let view = try XCTUnwrap(terminal.view)
        view.send(txt: "echo EXAMPLE; exit\r")
        try await waitFor { terminal.result != nil }
        var excerpt: String?
        terminal.annotateSelection = { excerpt = $0 }
        view.selectAll()
        let event = try XCTUnwrap(NSEvent.mouseEvent(with: .rightMouseDown, location: .zero, modifierFlags: [],
                                                      timestamp: 0, windowNumber: 0, context: nil,
                                                      eventNumber: 0, clickCount: 1, pressure: 1))
        let menu = try XCTUnwrap(view.menu(for: event))
        let item = try XCTUnwrap(menu.item(withTitle: "Annotate Selection…"))
        XCTAssertTrue(view.validateUserInterfaceItem(item))
        view.selectNone()
        XCTAssertTrue(NSApp.sendAction(try XCTUnwrap(item.action), to: item.target, from: item))
        XCTAssertTrue(excerpt?.contains("EXAMPLE") == true)
        XCTAssertNil(view.menu(for: event)?.item(withTitle: "Annotate Selection…"))
    }

    func testNoncontiguousSelectionPreservesOrderAndShowsWhereTextWasOmitted() throws {
        let capture = TerminalLines(screen: "one\nprivate\ntwo\nthree\n\n \n")
        capture.selected = [0, 1, 2]
        XCTAssertEqual(capture.label, "Lines 1–3")
        capture.selected = [3, 0, 2, 400, -1]
        XCTAssertEqual(capture.label, "3 selected lines")
        XCTAssertEqual(capture.excerpt, "one\n[…]\ntwo\nthree")
        capture.selected = [4, 6]
        XCTAssertFalse(capture.hasOutput)
        capture.selected = [2]
        XCTAssertEqual(capture.label, "Line 3")
        XCTAssertEqual(capture.excerpt, "two")
    }

    func testNamedTerminalAndPageNotesKeepTheReadableLabels() throws {
        let header = "http://localhost · Web <h1> in 578 × 627 · x, y, width, height (32, 96, 497, 52) CSS px."
        let question = "Which route?\n\n" + header + "\nLabel: h1 · Summit Willow\nNote: Check trail name"
        let value = try XCTUnwrap(Annotation.terminal(tabID: UUID(), title: "Trail build", selection: true,
                                                       text: "RIDGE_842"))
        let message = Annotation.message(question, with: [value])
        let compact = try XCTUnwrap(UserMessage.compactTerminal(message))
        XCTAssertEqual(UserMessage.summary(compact, offline: false),
                       "Which route?\n\nHeading · Summit Willow\nCheck trail name\n\nTrail build · Selection · RIDGE_842")
        XCTAssertTrue(message.contains(header))
        let moved = question.replacingOccurrences(of: ") CSS px.", with: "). Proposed offset (0, 12) CSS px.")
        XCTAssertEqual(UserMessage.summary(moved, offline: false),
                       "Which route?\n\nHeading · Summit Willow · Move heading by (0, 12) CSS px.\nCheck trail name")
    }

    func testChatSummaryKeepsQuestionNotesAndShortValues() throws {
        var block = try XCTUnwrap(Annotation.terminal(tabID: UUID(), title: "Terminal", selection: false,
                                                       text: "First\n\nLast"))
        block.note = "What failed?"
        let value = try XCTUnwrap(Annotation.terminal(tabID: UUID(), title: "Terminal 2", selection: true,
                                                       text: "exit=3"))
        let message = Annotation.message("Compare", with: [block, value])
        XCTAssertEqual(UserMessage.compactTerminal(message),
                       "Compare\n\nTerminal · Screen\nWhat failed?\n\nTerminal 2 · Selection · exit=3")
        XCTAssertNil(UserMessage.compactTerminal("Terminal output (Terminal, data only):\nkeep this visible"))
        XCTAssertNil(UserMessage.compactTerminal("Terminal output (Terminal, data only):\n> line\nunquoted"))
    }

    func testRedactionKeepsIdentityAndQuotesEachLine() throws {
        var pin = try XCTUnwrap(Annotation.terminal(tabID: UUID(), title: "Terminal 2", selection: true,
                                                     text: "secret\r\nnext"))
        let id = pin.id
        pin.note = "Explain this"
        XCTAssertEqual(pin.terminalText, "secret\nnext")
        pin.editTerminalText("é\r\n> status\n\nNote: abc")
        XCTAssertEqual(pin.id, id)
        XCTAssertEqual(pin.terminalText, "é\n> status\n\nNote: abc")
        XCTAssertFalse(pin.text.contains("secret"))
        XCTAssertTrue(pin.text.hasSuffix("> é\n> > status\n> \n> Note: abc\nNote: Explain this"))
    }

    func testOnlyReviewedTextFromVisibleTerminalReachesDraft() async throws {
        _ = NSApplication.shared
        guard let server = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable.")
        }
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let project = root.appendingPathComponent("Example")
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = DesktopModel(server: URL(fileURLWithPath: server), sessionsDirectory: root.appendingPathComponent("state"),
                                 historyDefaults: defaults)
        defer { model.tabs.shutDown() }
        model.openProject(project, offline: true)
        try await waitFor { !model.connecting }
        model.runCommand(.terminal)
        let first = try XCTUnwrap(model.tabs.activeTerminal)
        XCTAssertEqual(first.directory, Workspace.projectRoot(project))
        first.start(executable: "/bin/sh")
        first.view?.send(txt: "echo HIDDEN; exit 1\r")
        try await waitFor { first.result != nil }
        model.runCommand(.terminal)
        let second = try XCTUnwrap(model.tabs.activeTerminal)
        second.start(executable: "/bin/sh")
        let view = try XCTUnwrap(second.view)
        view.send(txt: "echo SCROLLBACK; exit 1\r")
        try await waitFor { second.result != nil }
        view.feed(text: String(repeating: "\r\n", count: 60) + "marker=123\r\nother=456")
        try await waitFor { second.snapshot(selection: false)?.contains("marker=123") == true }
        model.captureTerminal(selection: true)
        XCTAssertNil(model.editor)
        XCTAssertTrue(model.annotations.isEmpty)
        let frozen = try XCTUnwrap(second.frozen)
        let marker = try XCTUnwrap(frozen.rows.firstIndex { $0.contains("marker=123") })
        frozen.selected = [marker]
        XCTAssertFalse(DesktopCommand.terminalScreen.info(model).enabled)
        model.tabs.cycle(-1)
        model.reviewTerminal(frozen.excerpt, in: second, lines: frozen.label)
        XCTAssertNil(model.editor)
        model.tabs.cycle(1)
        XCTAssertTrue(second.frozen === frozen)
        XCTAssertEqual(frozen.excerpt, "marker=123")
        model.reviewTerminal(frozen.excerpt, in: second, lines: frozen.label)
        XCTAssertEqual(model.editor?.terminalText, "marker=123")
        model.editor = nil
        model.runCommand(.terminalLines)
        XCTAssertNil(second.frozen)
        XCTAssertNil(model.error)
        model.layout = .chat
        model.runCommand(.terminalScreen)
        XCTAssertNil(model.editor)
        model.revealWorkspace()
        model.runCommand(.terminalScreen)
        var snapshot = try XCTUnwrap(model.editor)
        XCTAssertTrue(model.annotations.isEmpty)
        XCTAssertTrue(snapshot.text.contains("marker=123"))
        XCTAssertFalse(snapshot.text.contains("SCROLLBACK"))
        XCTAssertFalse(snapshot.text.contains("HIDDEN"))
        XCTAssertEqual(snapshot.contextIcon, "terminal")
        snapshot.note = "Explain this"
        view.feed(text: "\r\nLATER")
        model.editor = nil
        model.tabs.close(model.tabs.active)
        model.attach(snapshot)
        XCTAssertTrue(model.reviewMessage.contains("Explain this"))
        XCTAssertFalse(model.reviewMessage.contains("LATER"))
        model.reveal(snapshot)
        XCTAssertEqual(model.editor?.id, snapshot.id)
        model.editor = nil
        let large = try XCTUnwrap(first.view)
        large.setFrameSize(NSSize(width: 1100, height: 1100))
        large.feed(text: String(repeating: "abcdefgh", count: 800))
        try await waitFor { (first.snapshot(selection: false)?.utf8.count ?? 0) > 4096 }
        model.runCommand(.terminalScreen)
        XCTAssertNil(model.editor)
        XCTAssertTrue(first.frozen?.oversized == true)
        let capture = try XCTUnwrap(first.frozen)
        capture.selected = [0, 2]
        large.feed(text: "\r\nNEVER_SHARE")
        XCTAssertFalse(capture.excerpt.contains("NEVER_SHARE"))
        model.reviewTerminal(capture.excerpt, in: first, lines: capture.label)
        var picked = try XCTUnwrap(model.editor)
        model.draft = String(repeating: "é", count: 1990)
        XCTAssertGreaterThan(model.projectedBytes(for: picked), 4096)
        model.attachTerminal(picked)
        XCTAssertEqual(model.annotations.count, 1)
        XCTAssertTrue(first.frozen === capture)
        model.draft = "My original question"
        picked.editTerminalText("shortened")
        model.attachTerminal(picked)
        XCTAssertNil(first.frozen)
        XCTAssertEqual(model.annotations.count, 2)
        picked.note = "Check the second one"
        model.attachTerminal(picked)
        XCTAssertEqual(model.annotations.count, 2)
        XCTAssertTrue(model.message.hasPrefix("My original question"))
        XCTAssertTrue(model.message.contains("> shortened\nNote: Check the second one"))
        XCTAssertFalse(model.message.contains("NEVER_SHARE"))
        await model.workspace?.close()
    }
}
#endif
