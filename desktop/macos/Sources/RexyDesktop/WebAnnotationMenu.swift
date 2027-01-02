import AppKit
import RexyClient
import SwiftUI

extension DesktopModel {
    func editPageText(_ browser: BrowserModel, tabID: UUID, selection: SurfaceSelection) {
        guard selection.editableText != nil else { return }
        let pin = attachedNote(on: browser.surfaceID, for: selection)
            ?? browser.annotation(tabID: tabID, selection: selection)
        editNote(pin, text: true)
    }

    func editNote(_ pin: Annotation, text: Bool = false) {
        guard let tab = tabs.items.first(where: { $0.id == pin.tabID }),
              case .browser(let browser) = tab.content, browser.picking,
              browser.surfaceID == pin.surfaceID, let value = pin.selection else {
            editor = pin
            return
        }
        // Sheet edits return to context review. Only inline page editing needs the canvas.
        review.showingDraft = false
        revealWorkspace()
        if tabs.active.id != tab.id { tabs.select(tab) }
        if restoreIfNeeded(pin, on: browser, target: value, then: { [weak self] in self?.editNote($0, text: text) }) { return }
        browser.cancelLookup()
        browser.history.record(value)
        browser.openNote(pin, editingText: text)
    }
}

/// Hit-test the secondary click itself. Hover and a previous selection can both be stale.
struct WebAnnotationMenu: NSViewRepresentable {
    let browser: BrowserModel
    let tabID: UUID
    let model: DesktopModel

    final class Target: NSView {
        var open: ((CGPoint, Target) -> Void)?
        override var isFlipped: Bool { true }
        override func hitTest(_ point: NSPoint) -> NSView? {
            guard let event = NSApp.currentEvent,
                  event.type == .rightMouseDown ||
                  (event.type == .leftMouseDown && event.modifierFlags.contains(.control)) else { return nil }
            return super.hitTest(point)
        }
        override func rightMouseDown(with event: NSEvent) {
            open?(convert(event.locationInWindow, from: nil), self)
        }
        override func mouseDown(with event: NSEvent) { rightMouseDown(with: event) }

        @objc func runItem(_ item: NSMenuItem) {
            (item.representedObject as? () -> Void)?()
        }
    }

    func makeNSView(context: Context) -> Target { Target(frame: .zero) }

    func updateNSView(_ view: Target, context: Context) {
        view.open = { point, view in
            browser.cancelLookup()
            browser.issue = nil
            browser.inspect(at: point, in: view.bounds.size, region: nil) { [weak view] value in
                guard let view, view.window != nil, model.tabs.active.id == tabID else { return }
                guard let value else {
                    browser.issue = browser.missedTarget
                    return
                }
                browser.history.record(value)
                show(value, at: point, in: view)
            }
        }
    }

    private func show(_ value: SurfaceSelection, at point: CGPoint, in view: Target) {
        let surface = browser.surfaceID
        let saved = model.attachedNote(on: surface, for: value)
        let pin = saved ?? browser.annotation(tabID: tabID, selection: value)
        let menu = NSMenu()
        func add(_ title: String, _ symbol: String, action: @escaping () -> Void) {
            let item = menu.addItem(withTitle: title, action: #selector(Target.runItem(_:)), keyEquivalent: "")
            item.image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil)
            item.target = view
            let invoke = {
                guard browser.surfaceID == surface, browser.picking,
                      model.tabs.active.id == tabID, browser.history.current == value else { return }
                action()
            }
            item.representedObject = invoke
        }
        if value.editableText != nil {
            add("Edit Text…", "character.cursor.ibeam") {
                model.editPageText(browser, tabID: tabID, selection: value)
            }
        }
        add(saved == nil ? "Add Comment…" : "Edit Comment…", "bubble.left") { model.editNote(pin) }
        add("Inspect", "ruler") { browser.inspecting = true }
        if let saved {
            add("Remove Annotation", "minus.circle") { model.remove(saved) }
        } else if model.sessionID != nil {
            add("Attach to Chat", "plus") { model.attach(pin) }
        }
        menu.addItem(.separator())
        if value.hasChanges {
            add("Reset Changes", "arrow.uturn.backward") { browser.history.record(value.original) }
        }
        if browser.layout?.parent == true {
            add("Select Parent", "arrow.up.to.line") { browser.locate("parent") }
        }
        if let label = value.localLabel, model.root != nil {
            add("Find Text in Project…", "doc.text.magnifyingglass") { model.execute(.find(label)) }
        }
        menu.popUp(positioning: nil, at: point, in: view)
    }
}
