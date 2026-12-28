import AppKit
import RexyClient
import SwiftUI

struct SavedTab: Codable, Equatable {
    let kind: String
    var value: String?
    var selected = false

    @MainActor
    init(_ tab: WorkspaceTab, root: URL) {
        switch tab.content {
        case .browser(let browser):
            kind = "browser"
            if let url = browser.webView.url ?? URL(string: browser.address), BrowserModel.allowed(url),
               var parts = URLComponents(url: url, resolvingAgainstBaseURL: false) {
                parts.query = nil
                parts.fragment = nil
                value = parts.string
            }
        case .files(let url):
            kind = "file"
            if let url, url.pathComponents.starts(with: root.pathComponents) {
                value = url.pathComponents.dropFirst(root.pathComponents.count).joined(separator: "/")
            }
        case .app: kind = "app"
        case .changes: kind = "changes"
        }
    }
}

extension WorkspaceTabs {
    func save(key: String, root: URL) {
        guard UserDefaults.standard.object(forKey: "desktop.saveTabs") as? Bool != false else { return }
        let entries = items.prefix(32).map { tab in
            var saved = SavedTab(tab, root: root)
            saved.selected = tab.id == active.id
            return saved
        }
        UserDefaults.standard.set(try? JSONEncoder().encode(entries), forKey: key)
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
