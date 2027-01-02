import SwiftUI
import WebKit
import RexyClient

enum LayoutMode { case split, chat, workspace }

@MainActor
struct WorkspaceTab: Identifiable {
    enum Content {
        case browser(BrowserModel)
        case files(URL?)
        case app
        case attachments
        case changes
        case reading(ReadingLocation)
        case terminal(TerminalSession)
    }

    let id = UUID()
    let content: Content

    var hasForegroundJob: Bool {
        guard case .terminal(let terminal) = content else { return false }
        return terminal.hasForegroundJob
    }

    var isChanges: Bool {
        if case .changes = content { return true }
        return false
    }

    var title: String {
        switch content {
        case .browser(let browser): browser.title
        case .files(let url): url?.lastPathComponent ?? "Files"
        case .attachments: "Chat files"
        case .app: "App Window"
        case .changes: "Changes"
        case .reading(let location): location.title
        case .terminal(let session): session.title
        }
    }

    var location: String {
        switch content {
        case .browser(let browser): browser.webView.url?.host ?? title
        case .files(let url): url?.path ?? title
        default: title
        }
    }

    var symbol: String {
        switch content {
        case .browser: "globe"
        case .files(let url):
            switch url?.pathExtension.lowercased() {
            case "swift": "swift"
            case "js", "ts", "tsx", "jsx": "atom"
            case "json": "curlybraces"
            case "css": "paintpalette"
            case "html": "chevron.left.forwardslash.chevron.right"
            case "rs", "go", "py": "terminal"
            default: "doc.text"
            }
        case .attachments: "paperclip"
        case .app: "macwindow"
        case .changes: "arrow.triangle.branch"
        case .reading: "book"
        case .terminal: "terminal"
        }
    }
}

/// A conversation owns live tabs, including WebKit navigation stacks, while its project is open.
@MainActor
@Observable
final class WorkspaceTabs {
    private(set) var items: [WorkspaceTab] = []
    private(set) var active: WorkspaceTab
    @ObservationIgnored private var recentTabs = [UUID]()
    let appWindow = MacWindowModel()
    private let store = WKWebsiteDataStore.nonPersistent()
    // The event stream carries image markers only. Keep a bounded, in-memory
    // preview after admission without adding image data to preferences or copied text.
    private(set) var recentImages: [(message: String, images: [Annotation])] = []

    func rememberImages(_ submitted: [Annotation], message: String) {
        let images = submitted.filter { $0.image != nil }
        guard !images.isEmpty else { return }
        recentImages.removeAll { $0.message == message }
        recentImages.insert((message, images), at: 0)
        var budget = 8 * 1024 * 1024
        recentImages = Array(recentImages.prefix(while: { batch in
            budget -= batch.images.reduce(0) { $0 + ($1.image?.utf8.count ?? 0) }
            return budget >= 0
        }).prefix(16))
    }

    var pendingFiles: [PendingFile] = []
    var attachmentSelection: String?
    var attachmentQuery = ""
    var focusAddress = UUID()
    var patch: URL?
    struct LineRequest {
        let id = UUID()
        let tabID: UUID
        let lines: ClosedRange<Int>
    }
    private(set) var lineRequest: LineRequest?
    private enum Closed { case browser(String, Bool, BrowserPosition), file(URL?), app, attachments, changes, reading(ReadingLocation) }
    private var closed: [(content: Closed, index: Int, position: FilePosition?)] = []
    var projectSearch = ProjectSearch()
    var fileRevision = UUID()
    private(set) var recentFiles: [URL] = []
    @ObservationIgnored private var positions: [UUID: FilePosition] = [:]
    var treeOverride: Bool?

    func rememberSelection(_ lines: ClosedRange<Int>?, in tabID: UUID) {
        guard active.id == tabID, case .files(.some) = active.content else { return }
        positions[tabID, default: FilePosition()].selection = lines
    }

    func rememberTopLine(_ line: Int?, in tabID: UUID) {
        guard active.id == tabID, case .files(.some) = active.content else { return }
        positions[tabID, default: FilePosition()].topLine = line
    }

    func filePosition(in tabID: UUID) -> FilePosition? { positions[tabID] }

    func previousSelection(in tabID: UUID) -> ClosedRange<Int>? { positions[tabID]?.selection }

    func title(for tab: WorkspaceTab) -> String {
        guard case .files(let file?) = tab.content else { return tab.title }
        let siblings = items.compactMap { item -> [String]? in
            guard item.id != tab.id, case .files(let other?) = item.content,
                  other.lastPathComponent == file.lastPathComponent else { return nil }
            return other.deletingLastPathComponent().pathComponents
        }
        guard !siblings.isEmpty else { return tab.title }
        let folder = file.deletingLastPathComponent().pathComponents
        var depth = 1
        while depth < folder.count && siblings.contains(where: { $0.suffix(depth) == folder.suffix(depth) }) {
            depth += 1
        }
        return tab.title + " · " + folder.suffix(depth).joined(separator: "/")
    }

    var hasUnfinishedNote: Bool {
        items.contains { tab in
            guard case .browser(let browser) = tab.content, let editor = browser.noteEditor else { return false }
            return editor.value != editor.initial
        }
    }

    var canReopen: Bool { !closed.isEmpty }

    var browserTabs: [WorkspaceTab] {
        items.filter { tab in
            if case .browser = tab.content { return true }
            return false
        }
    }

    /// An explicit shortcut only. A lone tab is not evidence that a proposal came from that page.
    var onlyBrowserTab: WorkspaceTab? {
        let pages = browserTabs
        return pages.count == 1 ? pages.first : nil
    }

    func rememberPreview(_ request: String, annotations: [Annotation], revising original: String? = nil) {
        let notes = annotations.filter { $0.selection?.unit == .css }
        // A text-only revision can reuse a confirmed page until navigation invalidates the link.
        if notes.isEmpty, let original, let tab = previewTab(for: original),
           case .browser(let browser) = tab.content {
            browser.rememberPreview(request, notes: [])
            return
        }
        guard let id = notes.first?.tabID, notes.allSatisfy({ $0.tabID == id }),
              let tab = items.first(where: { $0.id == id }), case .browser(let browser) = tab.content else { return }
        browser.rememberPreview(request, notes: notes)
    }

    func previewTab(for request: String) -> WorkspaceTab? {
        items.first { tab in
            guard case .browser(let browser) = tab.content else { return false }
            return browser.previewRequests.contains(request)
        }
    }

    private func projectPreviews(origin: URL?, perform: (WorkspaceTab, BrowserModel) -> Void) {
        for tab in browserTabs {
            guard case .browser(let browser) = tab.content, let url = browser.webView.url,
                  browser.localPreview == url || !browser.previewRequests.isEmpty ||
                  (origin != nil && RecentSites.origin(url) == origin?.absoluteString) else { continue }
            perform(tab, browser)
        }
    }

    func prepareProjectPreview(origin: URL?) {
        projectPreviews(origin: origin) { _, browser in browser.prepareComparison() }
    }

    func refreshProjectPreview(origin: URL?, notes: [Annotation]) {
        projectPreviews(origin: origin) { tab, browser in
            browser.refreshAfterEdit(hasNotes: notes.contains { $0.tabID == tab.id })
        }
    }

    func showPreview(_ id: UUID) {
        guard let tab = items.first(where: { $0.id == id }), case .browser(let browser) = tab.content else { return }
        select(tab)
        if !browser.pageLoaded && !browser.loading && !browser.canRetryPreview { focusAddress = UUID() }
    }

    func reorder(_ source: UUID, to target: UUID) {
        guard source != target, let from = items.firstIndex(where: { $0.id == source }),
              let to = items.firstIndex(where: { $0.id == target }) else { return }
        let moved = items.remove(at: from)
        items.insert(moved, at: to)
    }

    @discardableResult
    func reopen() -> String? {
        guard let entry = closed.popLast() else { return nil }
        let count = items.count
        switch entry.content {
        case .browser(let address, let opened, let position):
            let browser = newBrowser()
            browser.address = address
            browser.restorePosition(position)
            if opened { browser.navigate() }
        case .file(let url):
            if let url, !WorkspaceReference.isAvailable(url) {
                return "Cannot reopen \(url.lastPathComponent). The file is unavailable or its path has changed."
            }
            show(.files(url))
        case .attachments: show(.attachments)
        case .app: show(.app)
        case .changes: show(.changes)
        case .reading(let location): show(.reading(location))
        }
        // Reopening an already open file should just focus its current view.
        if items.count > count {
            positions[active.id] = entry.position
            let index = min(entry.index, items.count - 1)
            reorder(active.id, to: items[index].id)
        }
        return nil
    }

    func restore(_ entries: [SavedTab], root: URL) {
        var next: [WorkspaceTab] = []
        var restored: [UUID: FilePosition] = [:]
        var files: [URL?: Int] = [:]
        var readers: [Int64: Int] = [:]
        var selection = 0
        for entry in entries.prefix(Self.restorationLimit) {
            // If the selected file is gone, prefer the next tab, then the previous one.
            if entry.selected { selection = next.count }
            let tab: WorkspaceTab
            switch entry.kind {
            case "browser":
                let browser = BrowserModel(store: store)
                if let address = entry.value {
                    browser.address = address
                    if entry.linkedPreview == true { browser.restorePreview(address) }
                }
                if let position = entry.browserPosition { browser.restorePosition(position) }
                tab = WorkspaceTab(content: .browser(browser))
                routeLinks(browser, from: tab.id)
            case "file":
                let file: URL?
                if let path = entry.value {
                    guard let resolved = WorkspaceReference.file(path, root: root),
                          FileManager.default.isReadableFile(atPath: resolved.path) else { continue }
                    file = resolved
                } else {
                    file = nil // The Files pane has no path.
                }
                if let existing = files[file] {
                    if entry.selected { selection = existing }
                    continue
                }
                files[file] = next.count
                tab = WorkspaceTab(content: .files(file))
                if file != nil { restored[tab.id] = entry.position }
            case "reading":
                guard let sequence = entry.value.flatMap(Int64.init), sequence > 0 else { continue }
                if let existing = readers[sequence] {
                    if entry.selected { selection = existing }
                    continue
                }
                readers[sequence] = next.count
                tab = WorkspaceTab(content: .reading(ReadingLocation(sequence, block: entry.block)))
            case "attachments": tab = WorkspaceTab(content: .attachments)
            case "app": tab = WorkspaceTab(content: .app)
            case "changes": tab = WorkspaceTab(content: .changes)
            default: continue
            }
            next.append(tab)
        }
        guard !next.isEmpty else { return }
        shutDown()
        positions = restored
        items = next
        active = next[min(selection, next.count - 1)]
        returnToPicker = entries.first?.returnToPicker == true
    }

    // No browser or captured window exists until the user opens a tool.
    // The inactive selection is never added to the tab strip or persisted.
    init() {
        active = WorkspaceTab(content: .files(nil))
    }

    func leaveProject() {
        recentImages = []
        pendingFiles = []
        attachmentSelection = nil
        attachmentQuery = ""
        projectSearch = ProjectSearch()
        patch = nil
        lineRequest = nil
        for tab in items {
            if case .files = tab.content { close(tab) }
            if case .reading = tab.content { close(tab) }
            if case .terminal = tab.content { close(tab) }
            if case .browser(let browser) = tab.content { browser.unlinkPreview() }
        }
        closed.removeAll()
        recentFiles.removeAll()
    }

    private func routeLinks(_ browser: BrowserModel, from id: UUID) {
        browser.openLink = { [weak self] url in
            guard let self, self.active.id == id else { return }
            self.newBrowser(url)
        }
    }

    func showsPage(_ url: URL, in tab: WorkspaceTab) -> Bool {
        guard case .browser(let browser) = tab.content, browser.canReloadPreview,
              browser.issue == nil, !browser.webView.isLoading,
              let page = browser.webView.url else { return false }
        return Self.pageAddress(page) == Self.pageAddress(url)
    }

    func openPage(_ url: URL) {
        guard BrowserModel.allowed(url) else { return }
        // A request and its reply can both offer Open. Preserve the live
        // selection, scroll position and preview link when they agree.
        let destination = Self.pageAddress(url)
        if showsPage(url, in: active) { return }
        if let existing = items.first(where: { showsPage(url, in: $0) }) {
            select(existing)
            return
        }
        if case .browser(let browser) = active.content, browser.webView.url == nil,
           !browser.loading, !browser.webView.isLoading, browser.issue == nil,
           browser.address.isEmpty || URL(string: browser.address).map(Self.pageAddress) == destination ||
           browser.address == (UserDefaults.standard.string(forKey: "desktop.home") ?? "") {
            browser.address = url.absoluteString
            browser.navigate()
        } else {
            newBrowser(url)
        }
    }

    // WebKit supplies "/" for an empty HTTP path. Keep the query, fragment
    // and trailing slash on non-root paths significant.
    static func pageAddress(_ url: URL) -> URL {
        guard var parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              parts.percentEncodedPath.isEmpty else { return url }
        parts.percentEncodedPath = "/"
        return parts.url ?? url
    }

    @discardableResult
    func newBrowser(_ url: URL? = nil) -> BrowserModel {
        let browser = BrowserModel(store: store)
        let tab = WorkspaceTab(content: .browser(browser))
        routeLinks(browser, from: tab.id)
        let insertion = items.firstIndex { $0.id == active.id }.map { $0 + 1 } ?? items.endIndex
        items.insert(tab, at: insertion)
        select(tab)
        if let url {
            browser.address = url.absoluteString
            browser.navigate()
        } else {
            focusAddress = UUID()
        }
        return browser
    }

    func showFile(_ file: URL, lines: ClosedRange<Int>?) {
        show(.files(file))
        lineRequest = lines.map { LineRequest(tabID: active.id, lines: $0) }
    }

    // A previous preview can finish loading after the same file has opened in another tab.
    func takeLines(for tabID: UUID, file: URL) -> ClosedRange<Int>? {
        guard let request = lineRequest, request.tabID == tabID, active.id == tabID,
              case .files(let current) = active.content, current == file else { return nil }
        lineRequest = nil
        return request.lines
    }

    // A user-opened workspace stays available between tools. A pane opened
    // directly from chat (for example Reading view) returns to chat.
    @ObservationIgnored var returnToPicker = false
    private var terminalCount = 0

    func newTerminal(in directory: URL) {
        terminalCount += 1
        let title = terminalCount == 1 ? "Terminal" : "Terminal \(terminalCount)"
        let session = TerminalSession(title: title, directory: directory)
        session.onCleanExit = { [weak self, weak session] in
            guard let self, let session, let tab = items.first(where: {
                if case .terminal(let candidate) = $0.content { return candidate === session }
                return false
            }) else { return }
            close(tab)
        }
        show(.terminal(session))
    }

    var hasTerminal: Bool {
        items.contains {
            if case .terminal = $0.content { return true }
            return false
        }
    }

    var activeTerminal: TerminalSession? {
        guard case .terminal(let session) = active.content else { return nil }
        return session
    }

    func show(_ content: WorkspaceTab.Content) {
        let existing = items.first { tab in
            switch (tab.content, content) {
            case (.attachments, .attachments), (.app, .app), (.changes, .changes): true
            case (.files(let a), .files(let b)): a == b
            case (.reading(let a), .reading(let b)): a.sequence == b.sequence
            default: false
            }
        }
        if let existing, case .reading(let location) = existing.content,
           case .reading(let request) = content, let block = request.block, location !== request {
            location.jump(to: block)
        }
        let tab = existing ?? WorkspaceTab(content: content)
        if existing == nil { items.append(tab) }
        select(tab)
    }

    func closeToRight(of tab: WorkspaceTab) {
        guard let index = items.firstIndex(where: { $0.id == tab.id }) else { return }
        closeGroup(items.dropFirst(index + 1).reversed())
    }

    func closeGroup(_ group: [WorkspaceTab]) {
        if group.contains(where: \.hasForegroundJob) && !Self.confirmStop(present: { $0.runModal() }) { return }
        for item in group { close(item) }
    }

    func select(_ tab: WorkspaceTab) {
        guard items.contains(where: { $0.id == tab.id }) else { return }
        if active.id != tab.id { DesktopTelemetry.interaction(.switchTab) }
        if case .app = active.content, active.id != tab.id {
            if appWindow.inspectingControls { appWindow.resume() }
            if appWindow.active && appWindow.frame == nil { appWindow.stop() }
        }
        cancelLookup()
        #if DEBUG
        if case .reading(let location) = tab.content, active.id != tab.id {
            location.measurement = ReadingMeasurement(target: location.block)
        }
        #endif
        if active.id != tab.id {
            recentTabs.removeAll { $0 == tab.id || $0 == active.id }
            if items.contains(where: { $0.id == active.id }) { recentTabs.append(active.id) }
        }
        active = tab
        if case .files(let file?) = tab.content {
            recentFiles.removeAll { $0 == file }
            recentFiles.insert(file, at: 0)
            if recentFiles.count > 16 { recentFiles.removeLast() }
        }
    }

    func cycle(_ step: Int) {
        guard let index = items.firstIndex(where: { $0.id == active.id }) else { return }
        select(items[(index + step + items.count) % items.count])
    }

    func cancelLookup() {
        lineRequest = nil
        if case .browser(let browser) = active.content { browser.cancelLookup() }
        if case .app = active.content { appWindow.cancelLookup() }
    }

    func requestClose(_ tab: WorkspaceTab) {
        if tab.hasForegroundJob && !Self.confirmStop(present: { $0.runModal() }) { return }
        close(tab)
    }

    static func confirmStop(present: (NSAlert) -> NSApplication.ModalResponse) -> Bool {
        let alert = NSAlert()
        alert.messageText = "Stop running terminal commands?"
        alert.informativeText = "Closing the terminal interrupts foreground commands and discards the scrollback."
        alert.addButton(withTitle: "Cancel")
        alert.addButton(withTitle: "Stop and Close")
        return present(alert) == .alertSecondButtonReturn
    }

    func close(_ tab: WorkspaceTab) {
        guard let index = items.firstIndex(where: { $0.id == tab.id }) else { return }
        if case .reading = tab.content {
            DesktopTelemetry.interaction(.readerClose)
        } else {
            DesktopTelemetry.interaction(.workspaceClose)
        }
        let content: Closed?
        switch tab.content {
        case .browser(let browser):
            if browser.pageLoaded, let url = browser.webView.url,
               BrowserModel.allowed(url), browser.address == url.absoluteString {
                content = .browser(url.absoluteString, true, browser.position)
            } else {
                content = .browser(browser.address, false, browser.position)
            }
            browser.close()
        case .files(let url): content = .file(url)
        case .changes: content = .changes
        case .reading(let location): content = .reading(location)
        case .attachments: content = .attachments
        case .app: content = .app
        case .terminal(let session):
            session.stop()
            content = nil
        }
        if let content { closed.append((content, index, positions.removeValue(forKey: tab.id))) }
        if closed.count > 16 { closed.removeFirst() }
        if case .changes = tab.content { patch = nil }
        if case .app = tab.content { appWindow.stop() }
        recentTabs.removeAll { $0 == tab.id }
        items.remove(at: index)
        if items.isEmpty {
            active = WorkspaceTab(content: .files(nil))
        } else if active.id == tab.id {
            let previous = recentTabs.last.flatMap { id in items.first { $0.id == id } }
            select(previous ?? items[min(index, items.count - 1)])
        }
    }

    func stopTerminals() {
        for tab in items {
            if case .terminal(let session) = tab.content { session.stop() }
        }
    }

    func shutDown() {
        projectSearch = ProjectSearch()
        recentTabs.removeAll()
        positions.removeAll()
        recentFiles.removeAll()
        lineRequest = nil
        appWindow.stop()
        stopTerminals()
        for tab in items {
            if case .browser(let browser) = tab.content { browser.close() }
        }
    }
}
