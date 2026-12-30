import SwiftUI
import WebKit

/// Measurements use CSS pixels, including at a non-default page zoom.
struct PreviewPosition: Equatable {
    let scroll: CGPoint
    let size: CGSize
    let zoom: CGFloat
    let protected: Bool

    var caption: String {
        "\(Int(size.width)) × \(Int(size.height)) · \(Int((zoom * 100).rounded()))%"
    }

    func aligns(with other: Self) -> Bool {
        size == other.size && zoom == other.zoom && abs(scroll.x - other.scroll.x) < 1 &&
            abs(scroll.y - other.scroll.y) < 1
    }

    @MainActor static func read(_ web: WKWebView) async -> Self? {
        let script = """
        const protect = globalThis.rexyHasInput || !!document.querySelector("iframe,input[type=password]") ||
            document.activeElement?.matches("input,textarea,select,[contenteditable]")
        return [scrollX, scrollY, innerWidth, innerHeight, protect ? 1 : 0]
        """
        guard let raw = try? await web.callAsyncJavaScript(script, arguments: [:], in: nil, contentWorld: .defaultClient),
              let values = raw as? [Double], values.count == 5,
              values[2] > 0, values[3] > 0 else { return nil }
        return Self(scroll: CGPoint(x: values[0], y: values[1]),
                    size: CGSize(width: values[2], height: values[3]),
                    zoom: web.pageZoom, protected: values[4] != 0)
    }
}

struct PreviewFrame: Identifiable {
    let id = UUID()
    let image: NSImage
    let sample: PreviewSample?
    let position: PreviewPosition

    @MainActor static func capture(_ web: WKWebView, automatic: Bool) async -> Self? {
        guard let position = await PreviewPosition.read(web), !automatic || !position.protected else { return nil }
        let bounds = web.bounds
        guard bounds.width > 0, bounds.height > 0 else { return nil }
        let configuration = WKSnapshotConfiguration()
        // Keep the longest edge bounded even on a large Retina display.
        let factor = min(1, 1200 / max(bounds.width, bounds.height))
        configuration.snapshotWidth = NSNumber(value: Double(bounds.width * factor))
        guard let image = try? await web.takeSnapshot(configuration: configuration),
              !Task.isCancelled, let end = await PreviewPosition.read(web),
              position.aligns(with: end), !automatic || !end.protected else { return nil }
        return Self(image: image, sample: PreviewSample(image, title: web.title ?? ""), position: position)
    }
}

/// A tab owns its images. They never enter conversation storage or prompt attachments.
@MainActor @Observable
final class PreviewHistory {
    private(set) var original: PreviewFrame?
    private(set) var previous: PreviewFrame?
    private(set) var latest: PreviewFrame?
    private(set) var manual: PreviewFrame?
    private(set) var generation = UUID()
    @ObservationIgnored private var pending: Task<PreviewFrame?, Never>?

    func prepare(_ web: WKWebView) {
        pending?.cancel()
        pending = Task { await PreviewFrame.capture(web, automatic: true) }
    }

    func finishPreparation() async {
        _ = await pending?.value
    }

    func beforeReload(_ web: WKWebView, position: PreviewPosition) async -> PreviewFrame? {
        // A live reload can interrupt measurement between the file write and
        // the application event. Keep this frame until observation starts.
        if let frame = await pending?.value, frame.position.aligns(with: position) { return frame }
        return await PreviewFrame.capture(web, automatic: true)
    }

    func record(before: PreviewFrame?, after: PreviewFrame?) {
        if original == nil { original = before }
        previous = before
        latest = after
    }

    func setManual(_ frame: PreviewFrame) {
        manual = frame
    }

    func cancelPreparation() {
        pending?.cancel()
        pending = nil
    }

    func clear() {
        cancelPreparation()
        generation = UUID()
        original = nil
        previous = nil
        latest = nil
        manual = nil
    }
}
