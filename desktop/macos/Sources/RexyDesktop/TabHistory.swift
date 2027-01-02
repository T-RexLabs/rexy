import AppKit
import RexyClient
import SwiftUI

/// Only line numbers are stored. A newly opened preview reads the file again.
struct FilePosition: Codable, Equatable {
    var topLine: Int?
    var selection: ClosedRange<Int>?
}

struct SavedTab: Codable, Equatable {
    let kind: String
    var value: String?
    var selected = false
    var linkedPreview: Bool?
    var position: FilePosition?
    var block: Int?
    var browserPosition: BrowserPosition?
    var returnToPicker: Bool?

    @MainActor
    init(_ tab: WorkspaceTab, root: URL) {
        self.init(tab, base: Workspace.projectRoot(root).pathComponents)
    }

    @MainActor
    fileprivate init(_ tab: WorkspaceTab, base: [String]) {
        switch tab.content {
        case .browser(let browser):
            kind = "browser"
            browserPosition = browser.position
            if let url = browser.webView.url ?? URL(string: browser.address), BrowserModel.allowed(url),
               var parts = URLComponents(url: url, resolvingAgainstBaseURL: false) {
                parts.query = nil
                parts.fragment = nil
                value = parts.string
                if browser.localPreview == url, url.absoluteString == value { linkedPreview = true }
            }
        case .files(let url):
            kind = "file"
            if let file = url?.resolvingSymlinksInPath().standardizedFileURL,
               file.pathComponents.starts(with: base), file.pathComponents.count > base.count {
                value = file.pathComponents.dropFirst(base.count).joined(separator: "/")
            }
        case .attachments: kind = "attachments"
        case .app: kind = "app"
        case .terminal: kind = "terminal"
        case .changes: kind = "changes"
        case .reading(let location):
            kind = "reading"
            value = String(location.sequence)
            block = location.block
        }
    }
}

extension WorkspaceTabs {
    static let restorationLimit = 32

    func savedTabs(root: URL) -> [SavedTab] {
        let base = Workspace.projectRoot(root).pathComponents
        func snapshot(_ tab: WorkspaceTab) -> SavedTab? {
            if case .terminal = tab.content { return nil }
            var saved = SavedTab(tab, base: base)
            // A file outside the project must not become an empty Files pane.
            if case .files(.some) = tab.content, saved.value == nil { return nil }
            saved.selected = tab.id == active.id
            saved.position = filePosition(in: tab.id)
            return saved
        }
        var retained: [SavedTab] = []
        for tab in items {
            if let entry = snapshot(tab) { retained.append(entry) }
            if retained.count == Self.restorationLimit { break }
        }
        if retained.count == Self.restorationLimit, !retained.contains(where: \.selected),
           let selected = snapshot(active) {
            retained[Self.restorationLimit - 1] = selected
        }
        if !retained.isEmpty && returnToPicker { retained[0].returnToPicker = true }
        return retained
    }

    func save(key: String, root: URL) {
        guard UserDefaults.standard.object(forKey: "desktop.saveTabs") as? Bool != false else { return }
        UserDefaults.standard.set(try? JSONEncoder().encode(savedTabs(root: root)), forKey: key)
    }

    func restore(key: String, root: URL) {
        guard UserDefaults.standard.object(forKey: "desktop.saveTabs") as? Bool != false,
              let data = UserDefaults.standard.data(forKey: key),
              let entries = try? JSONDecoder().decode([SavedTab].self, from: data), !entries.isEmpty else { return }
        restore(entries, root: root)
    }
}

struct MiddleClick: NSViewRepresentable {
    let action: () -> Void
    final class Target: NSView {
        var close: (() -> Void)?
        override func hitTest(_ point: NSPoint) -> NSView? {
            guard NSApp.currentEvent?.type == .otherMouseDown else { return nil }
            return super.hitTest(point)
        }
        override func otherMouseDown(with event: NSEvent) {
            if event.buttonNumber == 2 { close?() }
        }
    }
    func makeNSView(context: Context) -> Target { Target(frame: .zero) }
    func updateNSView(_ view: Target, context: Context) { view.close = action }
}
