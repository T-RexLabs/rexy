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
        snapshot()
        if count > 0 { print(output.stringValue) }
        print("changes=\(count)")
        fflush(stdout)
    }

    func snapshot() {
        // Render only this fixture's own view for isolated desktop walkthroughs.
        if let file = ProcessInfo.processInfo.environment["REXY_FILTER_PREVIEW"],
           let view = output.window?.contentView?.superview {
            view.layoutSubtreeIfNeeded()
            if let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) {
                view.cacheDisplay(in: view.bounds, to: rep)
                try? rep.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: file), options: .atomic)
            }
        }
    }
}

final class Rows: NSView {
    override var isFlipped: Bool { true }
}

let controls = CommandLine.arguments.contains("--controls")

let app = NSApplication.shared
app.setActivationPolicy(.regular)
let window = NSWindow(contentRect: NSRect(x: 60, y: 120, width: 440, height: controls ? 420 : 220),
                      styleMask: [.titled, .closable, .resizable], backing: .buffered, defer: false)
window.isReleasedWhenClosed = false
window.title = "Rexy filter fixture"
let filter = Filter()
let box = NSButton(checkboxWithTitle: "Available only", target: filter, action: #selector(Filter.changed(_:)))
let password = NSSecureTextField()
password.placeholderString = "Excluded from inspection"
password.stringValue = "Fixture only"
let stack = NSStackView(views: [box, filter.output, password])
let query = NSTextField(string: "Initial fixture")
let scroll = NSScrollView()
if controls {
    stack.addArrangedSubview(query)
    query.widthAnchor.constraint(equalToConstant: 280).isActive = true
    let rows = Rows(frame: NSRect(x: 0, y: 0, width: 240, height: 800))
    for index in 1...32 {
        let row = NSTextField(labelWithString: "Trail \(index)")
        row.frame = NSRect(x: 8, y: 25 * (index - 1), width: 220, height: 24)
        rows.addSubview(row)
    }
    scroll.hasVerticalScroller = true
    scroll.autohidesScrollers = false
    scroll.scrollerStyle = .legacy
    scroll.documentView = rows
    stack.addArrangedSubview(scroll)
    scroll.widthAnchor.constraint(equalToConstant: 280).isActive = true
    scroll.heightAnchor.constraint(equalToConstant: 138).isActive = true
}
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
var intervention = CommandLine.arguments.contains("--intervene")
var lastText = query.stringValue
var lastOffset: CGFloat = 0
var ready = false
let timer = Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { _ in
    MainActor.assumeIsolated {
        guard window.isVisible else { app.terminate(nil); return }
        if ready && controls {
            if intervention && filter.count == 1 {
                intervention = false
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.7) { query.stringValue = "Manual edit" }
            }
            let bounds = scroll.contentView.bounds
            if lastText != query.stringValue || lastOffset != bounds.minY {
                if lastText != query.stringValue {
                    lastText = query.stringValue
                    print(lastText == "Cedar" ? "edited=Cedar" : "edited=other")
                }
                if lastOffset != bounds.minY {
                    lastOffset = bounds.minY
                    print(bounds.maxY == 800 ? "scroll=bottom" : "scroll=moved")
                }
                fflush(stdout)
                filter.snapshot()
            }
        }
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
