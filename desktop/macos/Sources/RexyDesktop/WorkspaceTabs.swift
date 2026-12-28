import SwiftUI
import WebKit

enum LayoutMode { case split, chat, workspace }

@MainActor
struct WorkspaceTab: Identifiable {
    enum Content {
        case browser(BrowserModel)
        case files(URL?)
        case app
        case changes
    }

    let id = UUID()
    let content: Content

    var title: String {
        switch content {
        case .browser(let browser): browser.title
        case .files(let url): url?.lastPathComponent ?? "Files"
        case .app: "App Window"
        case .changes: "Changes"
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
        case .files: "doc.text"
        case .app: "macwindow"
        case .changes: "arrow.triangle.branch"
        }
    }
}

/// A conversation owns live tabs, including WebKit navigation stacks, while its project is open.
@MainActor
@Observable
final class WorkspaceTabs {
    private(set) var items: [WorkspaceTab] = []
    private(set) var active: WorkspaceTab
    let appWindow = MacWindowModel()
    private let store = WKWebsiteDataStore.nonPersistent()
    var focusAddress = UUID()
    var patch: URL?

    init() {
        let browser = BrowserModel(store: store)
        active = WorkspaceTab(content: .browser(browser))
        items = [active, WorkspaceTab(content: .files(nil)), WorkspaceTab(content: .app),
                 WorkspaceTab(content: .changes)]
        routeLinks(browser, from: active.id)
    }

    private func routeLinks(_ browser: BrowserModel, from id: UUID) {
        browser.openLink = { [weak self] url in
            guard let self, self.active.id == id else { return }
            self.newBrowser(url)
        }
    }

    func newBrowser(_ url: URL? = nil) {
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
    }

    func show(_ content: WorkspaceTab.Content) {
        let existing = items.first { tab in
            switch (tab.content, content) {
            case (.app, .app), (.changes, .changes): true
            case (.files(let a), .files(let b)): a == b
            default: false
            }
        }
        let tab = existing ?? WorkspaceTab(content: content)
        if existing == nil { items.append(tab) }
        select(tab)
    }

    func closeToRight(of tab: WorkspaceTab) {
        guard let index = items.firstIndex(where: { $0.id == tab.id }) else { return }
        for item in items.dropFirst(index + 1).reversed() { close(item) }
    }

    func select(_ tab: WorkspaceTab) {
        guard items.contains(where: { $0.id == tab.id }) else { return }
        if case .app = active.content, active.id != tab.id, appWindow.active, appWindow.frame == nil {
            appWindow.stop()
        }
        cancelLookup()
        active = tab
    }

    func cycle(_ step: Int) {
        guard let index = items.firstIndex(where: { $0.id == active.id }) else { return }
        select(items[(index + step + items.count) % items.count])
    }

    func cancelLookup() {
        if case .browser(let browser) = active.content { browser.cancelLookup() }
        if case .app = active.content { appWindow.cancelLookup() }
    }

    func close(_ tab: WorkspaceTab) {
        guard let index = items.firstIndex(where: { $0.id == tab.id }) else { return }
        if case .browser(let browser) = tab.content { browser.close() }
        if case .changes = tab.content { patch = nil }
        if case .app = tab.content { appWindow.stop() }
        items.remove(at: index)
        if items.isEmpty {
            newBrowser()
        } else if active.id == tab.id {
            select(items[min(index, items.count - 1)])
        }
    }

    func shutDown() {
        appWindow.stop()
        for tab in items {
            if case .browser(let browser) = tab.content { browser.close() }
        }
    }
}
