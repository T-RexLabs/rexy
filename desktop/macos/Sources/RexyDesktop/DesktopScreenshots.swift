#if REXY_SCREENSHOTS
import AppKit
import RexyClient
import WebKit
import SwiftUI

/// Only compiled for the offline screenshot build. Never enumerate or capture other apps.
@MainActor
enum DesktopScreenshots {
    static func run(_ model: DesktopModel) async {
        guard let path = ProcessInfo.processInfo.environment["REXY_SCREENSHOT_DIR"] else { return }
        do {
            NSApp.activate()
            try await waitFor { NSApp.windows.contains { $0.isVisible && $0.frame.width >= 970 } }
            guard let window = NSApp.windows.first(where: { $0.isVisible && $0.frame.width >= 970 }) else { throw ClientError("Missing workspace window") }
            window.setFrame(NSRect(x: 0, y: 0, width: 1440, height: 900), display: true)
            let directory = URL(fileURLWithPath: path)
            let root = Bundle.main.bundleURL.deletingLastPathComponent()
            let project = root.appendingPathComponent("Fieldwork")
            let binary = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/rexy-server")
            let workspace = try await Workspace.connect(binary: binary, root: project,
                                                         state: root.appendingPathComponent("state"), offline: true)
            let capture = DesktopScreenshotsWriter(window: window, directory: directory)
            try await capture.save("01-welcome")
            for provider in [Provider.chatgpt, .openai] {
                model.sampleProvider = provider
                model.setupProvider(for: nil)
                try await waitFor { window.attachedSheet?.isVisible == true }
                if let sheet = window.attachedSheet {
                    let name = provider == .chatgpt ? "01-provider" : "01-api-key"
                    try await DesktopScreenshotsWriter(window: sheet, directory: directory).save(name)
                }
                model.showingProviders = false
                try await waitFor { window.attachedSheet == nil }
            }
            let settings = NSWindow(contentViewController: NSHostingController(
                rootView: DesktopSettings().environmentObject(model)))
            settings.title = "Rexy Settings"
            settings.center()
            try await DesktopScreenshotsWriter(window: settings, directory: directory).save("01-settings")
            settings.orderOut(nil)
            await model.resume(workspace, root: project)
            try await waitFor { model.sessionID != nil }
            try await tour(model, project: project, capture: capture)
            await workspace.close()
            exit(0)
        } catch {
            print("Screenshot error: \(error)")
            exit(1)
        }
    }

    private static func tour(_ model: DesktopModel, project: URL, capture: DesktopScreenshotsWriter) async throws {
        model.newBrowser()
        let tab = model.tabs.active
        guard case .browser(let browser) = tab.content else { throw ClientError("Missing browser") }
        browser.address = "http://127.0.0.1:38471"
        browser.navigate()
        model.draft = "Let’s adjust the spacing on the Fieldwork landing page."
        model.send()
        try await waitFor { browser.pageLoaded && !model.sending && model.transcript.messages.count >= 2 }
        browser.picking = true
        try await Task.sleep(for: .milliseconds(850))
        let script = "const b = document.querySelector('button').getBoundingClientRect(); [b.x+30, b.y+20]"
        guard let hit = try await browser.webView.evaluateJavaScript(script) as? [NSNumber], hit.count == 2 else {
            throw ClientError("Missing route button")
        }
        let point = CGPoint(x: hit[0].doubleValue, y: hit[1].doubleValue)
        browser.pick(start: point, delta: CGSize(width: 0, height: -28),
                     in: browser.webView.bounds.size) { _ in }
        try await waitFor { browser.history.current != nil }
        guard let move = browser.history.current else { throw ClientError("Missing move") }
        var annotation = browser.annotation(tabID: tab.id, selection: move)
        annotation.note = "Bring the route button closer to the heading."
        model.attach(annotation)
        try await capture.save("02-browser")
        browser.guides = true
        browser.preview(move)
        try await waitFor { browser.previewing || browser.issue != nil }
        try await capture.save("02-preview")
        guard browser.previewing else { throw ClientError("Preview failed") }
        browser.preview(nil)
        browser.guides = false
        model.tabs.show(.files(project.appendingPathComponent("site.css")))
        try await capture.save("03-files")
        model.layout = .workspace
        try await capture.save("03-files-expanded")
        model.layout = .split
        model.tabs.show(.app)
        try await capture.save("04-app-window")
        try await nativeSample(model, capture: capture)
        model.review.returningToTab = tab.id
        model.tabs.select(tab)
        model.showNotes()
        try await capture.save("06-notes")
        model.review.showingDraft = false
        model.tabs.appWindow.stop()
        model.annotations = [annotation]
        let prompt = try ReviewRequest.offlineMove(message: model.message, path: "site.css",
                                                    selector: "button", selection: move)
        model.send(proposal: prompt)
        try await waitFor { model.review.pending == 1 && model.review.diff != nil && !model.sending }
        try await capture.save("07-review")
        model.layout = .workspace
        model.review.split = true
        try await capture.save("07-review-split")
        model.review.split = false
        model.layout = .split
        capture.window.setFrame(NSRect(x: 0, y: 0, width: 1024, height: 680), display: true)
        try await capture.save("08-compact-review")
        model.layout = .chat
        try await capture.save("08-compact-return")
        model.layout = .split
        let alternative = move.moved(by: CGSize(width: 0, height: 12))
        model.attach(browser.annotation(tabID: tab.id, selection: alternative))
        let second = try ReviewRequest.offlineMove(message: model.message, path: "site.css",
                                                   selector: "button", selection: alternative)
        model.send(proposal: second)
        try await waitFor { model.review.pending == 2 && model.review.diff != nil && !model.sending }
        try await capture.save("08-compact-alternatives")
        model.tabs.show(.files(project.appendingPathComponent("site.css")))
        try await capture.save("09-compact-files")
    }

    // Use a real AppKit dialog as the sample frame, without screen recording or AX permission.
    private static func nativeSample(_ model: DesktopModel, capture: DesktopScreenshotsWriter) async throws {
        let dialog = NSAlert()
        dialog.icon = NSImage(systemSymbolName: "map.fill", accessibilityDescription: "Map")
        dialog.messageText = "Export this route?"
        dialog.informativeText = "Save a copy of the trail, waypoints and elevation data as a GPX file."
        let button = NSButton(checkboxWithTitle: "Include waypoints", target: nil, action: nil)
        let elevation = NSButton(checkboxWithTitle: "Include elevation data", target: nil, action: nil)
        let photos = NSButton(checkboxWithTitle: "Include photo locations", target: nil, action: nil)
        button.state = .on
        elevation.state = .on
        let settings = NSStackView(views: [button, elevation, photos])
        settings.orientation = .vertical
        settings.alignment = .leading
        settings.spacing = 12
        settings.frame.size = NSSize(width: 265, height: 92)
        dialog.accessoryView = settings
        dialog.addButton(withTitle: "Export Route")
        dialog.addButton(withTitle: "Cancel")
        dialog.layout()
        dialog.window.makeKeyAndOrderFront(nil)
        try await Task.sleep(for: .milliseconds(450))
        let sample = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".png")
        defer { try? FileManager.default.removeItem(at: sample) }
        try capture.snapshot(dialog.window, to: sample)
        guard let view = dialog.window.contentView?.superview,
              let image = NSImage(contentsOf: sample)?.cgImage(forProposedRect: nil, context: nil, hints: nil)
                ?? bitmap(view)?.cgImage,
              let geometry = WindowGeometry(view.bounds) else { throw ClientError("Missing dialog") }
        let frame = button.convert(button.bounds, to: view)
        let rect = view.isFlipped ? frame : CGRect(x: frame.minX, y: view.bounds.height - frame.maxY,
                                                   width: frame.width, height: frame.height)
        dialog.window.orderOut(nil)
        guard let target = geometry.control(role: "AXCheckBox", screenFrame: rect, depth: 1) else {
            throw ClientError("Missing waypoint control")
        }
        let app = model.tabs.appWindow
        let stream = WindowCapture()
        app.connect(stream)
        stream.receive?(.sharing(WindowSource(pid: getpid(), bundleID: "com.example.Fieldwork", name: "Fieldwork")))
        stream.receive?(.frame(WindowFrame(image: image, geometry: geometry, canMatchControls: true)))
        app.freeze(trusted: true) { _, bounds in WindowControls(geometry: bounds, elements: [target]) }
        try await waitFor { !app.inspecting }
        app.annotate()
        let center = CGPoint(x: rect.midX, y: rect.midY)
        app.pick(start: center, delta: CGSize(width: 12, height: 0), in: view.bounds.size) { _ in }
        if let selection = app.history.current {
            var note = app.annotation(tabID: model.tabs.active.id, selection: selection)
            note.note = "Indent the export options 12 points to the right."
            model.attach(note)
        }
        try await capture.save("05-native-annotation")
    }

    static func bitmap(_ view: NSView) -> NSBitmapImageRep? {
        guard let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return nil }
        view.cacheDisplay(in: view.bounds, to: rep)
        return rep
    }

    private static func waitFor(_ condition: () -> Bool) async throws {
        for _ in 0..<200 {
            if condition() { return }
            try await Task.sleep(for: .milliseconds(100))
        }
        throw ClientError("Screenshot fixture failed to reach the next state")
    }
}

@MainActor
private struct DesktopScreenshotsWriter {
    let window: NSWindow
    let directory: URL

    func save(_ name: String) async throws {
        window.makeKeyAndOrderFront(nil)
        try await Task.sleep(for: .milliseconds(850))
        guard window.isVisible, window.windowNumber > 0, let view = window.contentView else {
            throw ClientError("Workspace unavailable")
        }
        let url = directory.appendingPathComponent(name + ".png")
        try snapshot(window, to: url)
        if !FileManager.default.fileExists(atPath: url.path) {
            guard let data = DesktopScreenshots.bitmap(view.superview ?? view)?.representation(using: .png, properties: [:]) else {
                throw ClientError("Unable to capture the workspace")
            }
            try data.write(to: url)
        }
        print("Captured \(name) · \(window.frame.size)")
    }

    func snapshot(_ window: NSWindow, to url: URL) throws {
        guard window.isVisible, window.windowNumber > 0 else { throw ClientError("Missing window") }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
        process.arguments = ["-x", "-o", "-l\(window.windowNumber)", url.path]
        try process.run()
        process.waitUntilExit()
    }
}
#endif
