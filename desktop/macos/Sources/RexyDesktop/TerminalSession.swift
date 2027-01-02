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
    private(set) var title: String
    let originalTitle: String
    var finding = false
    var query = ""
    private(set) var matchStatus = ""

    func rename(_ name: String) {
        let cleaned = name.split(whereSeparator: { $0.isWhitespace || $0.isNewline }).joined(separator: " ")
        title = cleaned.isEmpty ? originalTitle : String(cleaned.prefix(48))
        #if canImport(SwiftTerm)
        view?.setAccessibilityLabel(title)
        #endif
    }
    let directory: URL
    private(set) var result: String?
    private(set) var stopped = false
    @ObservationIgnored var onCleanExit: (() -> Void)?
    var frozen: TerminalLines?

    init(title: String, directory: URL) {
        originalTitle = title
        self.title = title
        self.directory = directory
    }

    #if canImport(SwiftTerm)
    static let available = true
    private(set) var view: LocalProcessTerminalView?
    private(set) var shell = ""
    private let io = TerminalIO()
    var annotateSelection: ((String) -> Void)? {
        get { (view as? ShellView)?.annotateSelection }
        set { (view as? ShellView)?.annotateSelection = newValue }
    }

    func find(previous: Bool = false, reset: Bool = false) {
        guard let view, frozen == nil else { return }
        if reset { view.clearSearch() }
        guard !query.isEmpty else { matchStatus = ""; return }
        let span = DesktopTelemetry.begin(.terminalFind)
        defer { span?.end() }
        let found = previous ? view.findPrevious(query) : view.findNext(query)
        guard found else { matchStatus = "No matches"; return }
        let count = view.searchMatchSummary(query)
        matchStatus = count.index > 0 && count.total < 1000 ? "\(count.index) of \(count.total)" : "Match"
    }

    func closeFind() {
        guard finding else { return }
        finding = false
        query = ""
        matchStatus = ""
        view?.clearSearch()
    }

    func start(executable: String = ProcessInfo.processInfo.environment["SHELL"] ?? "/bin/zsh") {
        guard !stopped, view == nil || result != nil else { return }
        let span = DesktopTelemetry.begin(.terminalStart)
        defer { span?.end() }
        closeFind()
        frozen = nil
        result = nil
        let terminal = ShellView(frame: NSRect(x: 0, y: 0, width: 640, height: 400))
        terminal.setAccessibilityElement(true)
        terminal.setAccessibilityRole(.textArea)
        terminal.setAccessibilityLabel(title)
        terminal.font = .monospacedSystemFont(ofSize: 13, weight: .regular)
        terminal.nativeBackgroundColor = NSColor(FlightDeck.background)
        terminal.nativeForegroundColor = NSColor(FlightDeck.text)
        terminal.session = self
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
        onCleanExit = nil
        annotateSelection = nil
        frozen = nil
        closeFind()
        stopped = true
        view?.terminate()
        view = nil
    }

    func finishCapture() {
        closeFind()
        view?.selectNone()
        if frozen != nil { (view as? ShellView)?.focusOnMount = false }
        frozen = nil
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
    func finishCapture() {}
    func snapshot(selection: Bool) -> String? { nil }
    #endif
}

#if canImport(SwiftTerm)
private final class ShellView: LocalProcessTerminalView {
    // A stock macOS zsh can inherit status 1 from its startup scripts.
    // Recognize a bare exit or EOF without retaining any typed characters.
    private var matched: Int? = 0
    private(set) var requestedExit = false

    private var exitMonitor: Any?

    private func checkExit(_ event: NSEvent) {
        requestedExit = false
        switch event.characters {
        case "\u{4}":
            requestedExit = matched == 0
        case "\r", "\n":
            requestedExit = matched == 4
            matched = 0
        case "\u{3}", "\u{15}":
            matched = 0
        default:
            if let count = matched, count < 4, event.characters == ["e", "x", "i", "t"][count] {
                matched = count + 1
            } else {
                matched = nil
            }
        }
    }

    var annotateSelection: ((String) -> Void)?

    override func menu(for event: NSEvent) -> NSMenu? {
        let standard = super.menu(for: event)
        guard annotateSelection != nil, let text = getSelection(), !text.isEmpty else { return standard }
        let menu = standard?.copy() as? NSMenu ?? NSMenu()
        if menu.items.isEmpty {
            menu.addItem(withTitle: "Copy", action: #selector(copy(_:)), keyEquivalent: "")
        }
        menu.addItem(.separator())
        let item = menu.addItem(withTitle: "Annotate Selection…", action: #selector(reviewSelection(_:)), keyEquivalent: "")
        item.target = self
        item.representedObject = text
        return menu
    }

    override func validateUserInterfaceItem(_ item: NSValidatedUserInterfaceItem) -> Bool {
        if item.action == #selector(reviewSelection(_:)) { return annotateSelection != nil }
        return super.validateUserInterfaceItem(item)
    }

    @objc private func reviewSelection(_ sender: NSMenuItem) {
        if let text = sender.representedObject as? String { annotateSelection?(text) }
    }

    // A reattached shell must not intercept the user's next message.
    weak var session: TerminalSession?
    var focusOnMount = true

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if let exitMonitor {
            NSEvent.removeMonitor(exitMonitor)
            self.exitMonitor = nil
        }
        guard let window else { return }
        // SwiftTerm delivers input directly to the PTY. Observe only this
        // responder's events and never consume or modify a keystroke.
        exitMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            if let self, event.window?.firstResponder === self { self.checkExit(event) }
            return event
        }
        guard focusOnMount else {
            focusOnMount = true
            return
        }
        // The picker restores the composer's caret as it dismisses.
        // Wait until AppKit has installed the terminal in its final window.
        DispatchQueue.main.async { [weak self, weak window] in
            guard let self, let window, self.window === window, window.attachedSheet == nil,
                  self.session?.finding != true else { return }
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
        DesktopTelemetry.interaction(.terminalExit)
        if exitCode == 0 || (exitCode == 1 && (source as? ShellView)?.requestedExit == true), frozen == nil, let onCleanExit {
            onCleanExit()
            return
        }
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
