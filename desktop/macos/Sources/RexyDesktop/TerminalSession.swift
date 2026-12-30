import AppKit
import RexyClient
#if canImport(SwiftTerm)
import SwiftTerm
#endif

/// The tab owns the PTY and scrollback. Removing a pane from the view tree
/// (for example to read another answer) must not hang up the shell.
@MainActor
@Observable
final class TerminalSession {
    let title: String
    let directory: URL
    private(set) var result: String?
    private(set) var stopped = false
    var selectionPrompt: String?

    init(title: String, directory: URL) {
        self.title = title
        self.directory = directory
    }

    #if canImport(SwiftTerm)
    static let available = true
    private(set) var view: LocalProcessTerminalView?
    private(set) var shell = ""
    private let io = TerminalIO()
    var onSelection: (() -> Void)? {
        get { io.onSelection }
        set { io.onSelection = newValue }
    }

    func start(executable: String = ProcessInfo.processInfo.environment["SHELL"] ?? "/bin/zsh") {
        guard !stopped, view == nil || result != nil else { return }
        selectionPrompt = nil
        result = nil
        let terminal = ShellView(frame: NSRect(x: 0, y: 0, width: 640, height: 400))
        terminal.setAccessibilityElement(true)
        terminal.setAccessibilityRole(.textArea)
        terminal.setAccessibilityLabel(title)
        terminal.font = .monospacedSystemFont(ofSize: 13, weight: .regular)
        terminal.nativeBackgroundColor = NSColor(FlightDeck.background)
        terminal.nativeForegroundColor = NSColor(FlightDeck.text)
        terminal.processDelegate = self
        terminal.terminalDelegate = io
        view = terminal
        shell = URL(fileURLWithPath: executable).lastPathComponent
        // Never forward the desktop provider's credentials or helper settings.
        let env = ProcessInfo.processInfo.environment
        var child = ["TERM=xterm-256color", "COLORTERM=truecolor", "SHELL=" + executable,
                     "HOME=" + NSHomeDirectory(), "USER=" + NSUserName(), "LOGNAME=" + NSUserName(),
                     "PATH=" + (env["PATH"] ?? "/usr/bin:/bin:/usr/sbin:/sbin"),
                     "LANG=" + (env["LANG"] ?? "en_US.UTF-8")]
        for key in ["TMPDIR", "SSH_AUTH_SOCK"] {
            if let value = env[key] { child.append(key + "=" + value) }
        }
        terminal.startProcess(executable: executable, args: ["-l"], environment: child,
                              currentDirectory: directory.path)
    }

    var hasForegroundJob: Bool {
        guard let process = view?.process, process.running,
              case .success(let fd?) = process.duplicatePrimaryDescriptor() else { return false }
        defer { Darwin.close(fd) }
        let group = tcgetpgrp(fd)
        return group > 0 && group != process.shellPid
    }

    func stop() {
        onSelection = nil
        stopped = true
        view?.terminate()
        view = nil
    }

    func snapshot(selection: Bool) -> String? {
        guard let view else { return nil }
        if selection { return view.getSelection() }
        var rows = view.terminalStateSnapshot().visibleRows.map(\.text)
        while rows.last?.isEmpty == true { rows.removeLast() }
        return rows.joined(separator: "\n")
    }
    #else
    static let available = false
    var hasForegroundJob: Bool { false }
    func stop() {}
    func snapshot(selection: Bool) -> String? { nil }
    #endif
}

#if canImport(SwiftTerm)
private final class ShellView: LocalProcessTerminalView {
    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        guard let window else { return }
        // The picker restores the composer's caret as it dismisses.
        // Wait until AppKit has installed the terminal in its final window.
        DispatchQueue.main.async { [weak self, weak window] in
            guard let self, let window, self.window === window, window.attachedSheet == nil else { return }
            window.makeFirstResponder(self)
        }
    }

    override func accessibilityValue() -> Any? {
        terminalStateSnapshot().visibleRows.map(\.text).joined(separator: "\n")
            .trimmingCharacters(in: .newlines)
    }
}

// Forward input and resize only. Keep TerminalViewDelegate's empty clipboard
// handlers so escape sequences cannot read or overwrite the Mac clipboard.
@MainActor
private final class TerminalIO: TerminalViewDelegate {
    var onSelection: (() -> Void)?
    func selectionFinished(source: TerminalView) { onSelection?() }

    func send(source: TerminalView, data: ArraySlice<UInt8>) {
        (source as? LocalProcessTerminalView)?.send(source: source, data: data)
    }

    func sizeChanged(source: TerminalView, newCols: Int, newRows: Int) {
        (source as? LocalProcessTerminalView)?.sizeChanged(source: source, newCols: newCols, newRows: newRows)
    }

    func setTerminalTitle(source: TerminalView, title: String) {}
    func hostCurrentDirectoryUpdate(source: TerminalView, directory: String?) {}
    func scrolled(source: TerminalView, position: Double) {}
    func rangeChanged(source: TerminalView, startY: Int, endY: Int) {}
}

extension TerminalSession: LocalProcessTerminalViewDelegate {
    func processTerminated(source: TerminalView, exitCode: Int32?) {
        guard source === view else { return }
        result = exitCode.map { "Exited with status \($0)" } ?? "Shell ended"
    }

    func processFailedToStart(source: TerminalView, error: LocalProcessError) {
        if source === view { result = "Couldn’t start \(shell)" }
    }

    func sizeChanged(source: LocalProcessTerminalView, newCols: Int, newRows: Int) {}
    func setTerminalTitle(source: LocalProcessTerminalView, title: String) {}
    func hostCurrentDirectoryUpdate(source: TerminalView, directory: String?) {}
}
#endif

extension Annotation {
    var isTerminalOutput: Bool { context.hasPrefix("Terminal output (") }

    static func terminal(tabID: UUID, title: String, selection: Bool, text: String) -> Self? {
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        let label = title + (selection ? " · Selection" : " · Screen")
        let excerpt = text.split(separator: "\n", omittingEmptySubsequences: false)
            .map { "> " + $0 }.joined(separator: "\n")
        var pin = Annotation(tabID: tabID, control: "Terminal output (\(label), data only):\n" + excerpt)
        pin.localLabel = label
        return pin
    }
}

extension DesktopModel {
    func captureTerminal(selection: Bool) {
        guard DesktopCommand.terminalScreen.info(self).enabled, let session = tabs.activeTerminal else { return }
        let text = session.snapshot(selection: selection) ?? ""
        guard text.utf8.count <= 4096 else {
            session.selectionPrompt = "Select fewer lines to fit the message limit."
            return
        }
        guard let pin = Annotation.terminal(tabID: tabs.active.id, title: session.title, selection: selection, text: text)
        else {
            session.selectionPrompt = selection ? "Drag over the text to annotate." : "Empty screen. Select text to annotate."
            return
        }
        guard pin.text.utf8.count <= 4096 else {
            session.selectionPrompt = "Select fewer lines to fit the message limit."
            return
        }
        session.selectionPrompt = nil
        editor = pin
    }
}
