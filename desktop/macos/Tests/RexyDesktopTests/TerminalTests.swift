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

    func testInteractiveShellStartsInProjectAndRetainsExitOutputUntilRestart() async throws {
        _ = NSApplication.shared
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("shell " + UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let terminal = TerminalSession(title: "Terminal", directory: folder)
        defer { terminal.stop() }
        terminal.start(executable: "/bin/sh")
        let view = try XCTUnwrap(terminal.view)
        XCTAssertNil(view.terminalDelegate?.clipboardRead(source: view))
        view.send(txt: "pwd; test -t 0 && printf 'PTY_%d\\n' 319; exit 7\r")
        try await waitFor { terminal.result != nil }
        XCTAssertEqual(terminal.result, "Exited with status 7")
        let output = try XCTUnwrap(terminal.snapshot(selection: false))
        XCTAssertTrue(output.contains(folder.lastPathComponent))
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
        first.view?.send(txt: "echo HIDDEN; exit\r")
        try await waitFor { first.result != nil }
        model.runCommand(.terminal)
        let second = try XCTUnwrap(model.tabs.activeTerminal)
        second.start(executable: "/bin/sh")
        let view = try XCTUnwrap(second.view)
        view.send(txt: "echo SCROLLBACK; exit\r")
        try await waitFor { second.result != nil }
        view.feed(text: String(repeating: "\r\n", count: 60) + "marker=123\r\nother=456")
        try await waitFor { second.snapshot(selection: false)?.contains("marker=123") == true }
        model.captureTerminal(selection: true)
        XCTAssertNil(model.editor)
        XCTAssertTrue(model.annotations.isEmpty)
        XCTAssertNotNil(second.selectionPrompt)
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
        XCTAssertTrue(first.selectionPrompt?.contains("limit") == true)
        await model.workspace?.close()
    }
}
#endif
