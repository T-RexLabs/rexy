import AppKit

// Standalone inspection target. Count invocations independently from Rexy.
final class Filter: NSObject {
    let output = NSTextField(labelWithString: "")
    var count = 0

    @objc func changed(_ box: NSButton) {
        count += 1
        render(box.state == .on)
    }

    func render(_ active: Bool) {
        output.stringValue = (active ? "Oak, Spruce" : "Oak, Spruce, Pine") + " · Changes \(count)"
        // Render only this fixture's own view for isolated desktop walkthroughs.
        if let file = ProcessInfo.processInfo.environment["REXY_FILTER_PREVIEW"],
           let view = output.window?.contentView?.superview {
            view.layoutSubtreeIfNeeded()
            if let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) {
                view.cacheDisplay(in: view.bounds, to: rep)
                try? rep.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: file), options: .atomic)
            }
        }
        if count > 0 { print(output.stringValue) }
        print("changes=\(count)")
        fflush(stdout)
    }
}

let app = NSApplication.shared
app.setActivationPolicy(.regular)
let window = NSWindow(contentRect: NSRect(x: 60, y: 120, width: 440, height: 220),
                      styleMask: [.titled, .closable, .resizable], backing: .buffered, defer: false)
window.isReleasedWhenClosed = false
window.title = "Rexy filter fixture"
let filter = Filter()
let box = NSButton(checkboxWithTitle: "Available only", target: filter, action: #selector(Filter.changed(_:)))
let password = NSSecureTextField()
password.placeholderString = "Excluded from inspection"
password.stringValue = "Fixture only"
let stack = NSStackView(views: [box, filter.output, password])
stack.orientation = .vertical
stack.spacing = 16
stack.translatesAutoresizingMaskIntoConstraints = false
let view = window.contentView!
view.addSubview(stack)
NSLayoutConstraint.activate([stack.centerXAnchor.constraint(equalTo: view.centerXAnchor),
                             stack.centerYAnchor.constraint(equalTo: view.centerYAnchor),
                             password.widthAnchor.constraint(equalToConstant: 220)])
window.orderBack(nil)
var duplicate: NSWindow?
if CommandLine.arguments.contains("--duplicate") {
    duplicate = NSWindow(contentRect: window.contentRect(forFrameRect: window.frame),
                         styleMask: window.styleMask, backing: .buffered, defer: false)
    duplicate?.title = window.title
    duplicate?.setFrame(window.frame, display: true)
    duplicate?.orderBack(nil)
}
// The window server can assign the final number after the app launches.
// Publish the fixture only once its own window is visible to the system.
var ready = false
let timer = Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { _ in
    MainActor.assumeIsolated {
        guard window.isVisible else { app.terminate(nil); return }
        guard !ready else { return }
        let number = CGWindowID(window.windowNumber)
        guard let windows = CGWindowListCopyWindowInfo(.optionIncludingWindow, number) as? [[String: Any]],
              windows.first?[kCGWindowOwnerPID as String] as? pid_t == getpid(),
              let bounds = windows.first?[kCGWindowBounds as String] as? NSDictionary,
              let rect = CGRect(dictionaryRepresentation: bounds) else { return }
        ready = true
        print("window=\(number) \(rect.minX) \(rect.minY) \(rect.width) \(rect.height)")
        filter.render(false)
    }
}
app.run()
