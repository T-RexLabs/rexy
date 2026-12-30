import WebKit

/// Compare small local samples instead of retaining a series of full-size snapshots.
struct PreviewSample: Equatable {
    let title: String
    private let pixels: Data

    @MainActor init?(_ image: NSImage, title: String) {
        guard let source = image.cgImage(forProposedRect: nil, context: nil, hints: nil),
              let context = CGContext(data: nil, width: 240, height: 160, bitsPerComponent: 8,
                                      bytesPerRow: 960, space: CGColorSpaceCreateDeviceRGB(),
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return nil }

        context.interpolationQuality = .high
        context.draw(source, in: CGRect(x: 0, y: 0, width: 240, height: 160))
        guard let bytes = context.data else { return nil }
        pixels = Data(bytes: bytes, count: context.bytesPerRow * context.height)
        self.title = title
    }
}

enum PreviewBuild {
    case settled(PreviewFrame)
    case unchanged
    case errorOverlay
    case unsettled
    case interrupted

    /// A page can replace the DOM after didFinish, or update CSS without a navigation.
    /// Require two matching samples. Never accept a busy page or an error overlay.
    @MainActor static func observe(_ web: WKWebView, before: PreviewFrame?, checks: Int,
                                   active: () -> Bool) async -> Self {
        var last: PreviewSample?
        var result = Self.unsettled
        let baseline = before?.sample
        for _ in 0..<checks {
            do {
                try await Task.sleep(for: .milliseconds(350))
            } catch {
                return .interrupted
            }
            guard active(), let state = await state(web), active() else { return .interrupted }
            switch state {
            case "error", "busy":
                result = state == "error" ? .errorOverlay : .unsettled
                last = nil
            default:
                guard let frame = await PreviewFrame.capture(web, automatic: true),
                      active(), let sample = frame.sample else { return .interrupted }
                if let before, !frame.position.aligns(with: before.position) { return .interrupted }
                if sample == last, sample != baseline { return .settled(frame) }
                last = sample
                result = sample == baseline ? .unchanged : .unsettled
            }
        }
        return result
    }

    @MainActor private static func state(_ web: WKWebView) async -> String? {
        let script = """
        if (document.querySelector('vite-error-overlay,webpack-dev-server-client-overlay,' +
            '#webpack-dev-server-client-overlay,[data-nextjs-dialog-overlay],astro-error-overlay')) return 'error'
        if (document.readyState !== 'complete' || document.fonts.status === 'loading' ||
            document.querySelector('body[aria-busy=true],main[aria-busy=true],#root[aria-busy=true]')) return 'busy'
        return 'ready'
        """
        return try? await web.callAsyncJavaScript(script, arguments: [:], in: nil,
                                                 contentWorld: .defaultClient) as? String
    }

    @MainActor static func hasLiveClient(_ web: WKWebView) async -> Bool {
        let script = """
        if (document.querySelector('script[src*="/@vite/client"], nextjs-portal')) return true
        // Hydration can remove the tag while the client remains connected.
        return performance.getEntriesByType('resource').some(entry =>
            entry.initiatorType === 'script' && new URL(entry.name).pathname.endsWith('/@vite/client'))
        """
        let value = try? await web.callAsyncJavaScript(script, arguments: [:], in: nil,
                                                       contentWorld: .defaultClient)
        return value as? Bool == true
    }
}
