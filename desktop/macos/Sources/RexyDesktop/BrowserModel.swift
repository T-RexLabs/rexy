import RexyClient
import SwiftUI
import WebKit

enum PreviewWidth: String, CaseIterable {
    case desktop = "Desktop", tablet = "Tablet", phone = "Phone"

    var limit: CGFloat {
        switch self {
        case .desktop: .infinity
        case .tablet: 620
        case .phone: 375
        }
    }

    var symbol: String {
        switch self {
        case .desktop: "desktopcomputer"
        case .tablet: "ipad"
        case .phone: "iphone"
        }
    }
}

@MainActor
@Observable
final class BrowserModel: NSObject, WKNavigationDelegate, AnnotationSurface {
    let webView: WKWebView
    var address = UserDefaults.standard.string(forKey: "desktop.home") ?? "http://localhost:3000"
    var title = "Browser"
    var favicon: NSImage?
    var progress: Double = 0
    var suggestions: [String] = UserDefaults.standard.stringArray(forKey: "desktop.origins") ?? []
    private var progressObservation: NSKeyValueObservation?

    var displayAddress: String {
        guard let url = webView.url, url.absoluteString == address, Self.allowed(url) else { return address }
        let host = url.host ?? ""
        if url.path == "/" || url.path.isEmpty, url.query == nil && url.fragment == nil {
            return host + (url.port.map { ":\($0)" } ?? "")
        }
        return address
    }
    var issue: String?
    var pageLoaded = false
    var loading = false
    var canGoBack = false
    var canGoForward = false
    var openLink: ((URL) -> Void)?
    var width = PreviewWidth.desktop {
        didSet { invalidateSurface() }
    }
    var zoom = 100 {
        didSet {
            invalidateSurface()
            webView.pageZoom = CGFloat(zoom) / 100
        }
    }
    var picking = false {
        didSet {
            invalidateSurface()
            tool = .select
        }
    }
    var tool = PickTool.select {
        didSet { cancelLookup() }
    }
    private(set) var surfaceID = UUID()
    private(set) var hover: SurfaceSelection?
    var layout: ElementLayout?
    var previewing = false
    var guides = false
    var history = SelectionHistory() {
        didSet {
            if previewing && history.current != oldValue.current { preview(nil) }
            if let layout, !layout.matches(history.current) { self.layout = nil }
        }
    }
    @ObservationIgnored private(set) var lookup = UUID()
    @ObservationIgnored var previewRequest = UUID()
    @ObservationIgnored private var hoverID = UUID()
    @ObservationIgnored private var hoverBusy = false
    @ObservationIgnored private var queuedHover: CGPoint?
    private var closed = false
    private var titleObservation: NSKeyValueObservation?
    private var urlObservation: NSKeyValueObservation?

    init(store: WKWebsiteDataStore) {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = store
        webView = WKWebView(frame: .zero, configuration: config)
        super.init()
        webView.navigationDelegate = self
        progressObservation = webView.observe(\.estimatedProgress, options: [.new]) { [weak self] _, _ in
            Task { @MainActor [weak self] in
                guard let self, !self.closed else { return }
                self.progress = self.webView.estimatedProgress
            }
        }
        urlObservation = webView.observe(\.url, options: [.new]) { [weak self] _, _ in
            Task { @MainActor [weak self] in
                guard let self, !self.closed, self.pageLoaded, let url = self.webView.url,
                      self.address != url.absoluteString else { return }
                self.address = url.absoluteString
                self.picking = false
                self.canGoBack = self.webView.canGoBack
                self.canGoForward = self.webView.canGoForward
            }
        }
        // WebKit can deliver the first title after didFinish. Client-side routes can change it again.
        titleObservation = webView.observe(\.title, options: [.new]) { [weak self] _, _ in
            Task { @MainActor [weak self] in
                self?.updateTitle()
            }
        }
    }

    func close() {
        closed = true
        picking = false
        progressObservation?.invalidate()
        urlObservation?.invalidate()
        urlObservation = nil
        titleObservation?.invalidate()
        titleObservation = nil
        openLink = nil
        webView.navigationDelegate = nil
        webView.stopLoading()
        invalidateSurface()
    }

    static func allowed(_ url: URL) -> Bool {
        guard let scheme = url.scheme?.lowercased(), ["http", "https"].contains(scheme),
              let host = url.host, !host.isEmpty else { return false }
        return url.user == nil && url.password == nil
    }

    func stopLoading() {
        webView.stopLoading()
        loading = false
        issue = nil
    }

    func navigate() {
        let value = address.trimmingCharacters(in: .whitespacesAndNewlines)
        let host = value.prefix { $0 != ":" && $0 != "/" }
        let local = ["localhost", "127.0.0.1"].contains(String(host)) || value.hasPrefix("[::1]")
        let location = value.contains("://") ? value : (local ? "http://" : "https://") + value
        guard let url = URL(string: location), Self.allowed(url) else {
            issue = "Enter an HTTP or HTTPS address without credentials."
            return
        }
        issue = nil
        webView.load(URLRequest(url: url))
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        guard let url = action.request.url, Self.allowed(url) || url.absoluteString == "about:blank" else {
            decisionHandler(.cancel)
            return
        }
        if action.targetFrame == nil {
            decisionHandler(.cancel)
            if action.navigationType == .linkActivated, Self.allowed(url),
               action.request.httpMethod == "GET" {
                openLink?(url)
            }
        } else {
            decisionHandler(.allow)
        }
    }

    func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
        picking = false
        pageLoaded = false
        favicon = nil
        loading = true
        issue = nil
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        address = webView.url?.absoluteString ?? address
        if let url = webView.url, Self.allowed(url),
           var parts = URLComponents(url: url, resolvingAgainstBaseURL: false) {
            parts.query = nil
            parts.fragment = nil
            parts.path = ""
            if let origin = parts.string, UserDefaults.standard.object(forKey: "desktop.originsEnabled") as? Bool != false {
                suggestions = Array(([origin] + suggestions.filter { $0 != origin }).prefix(12))
                UserDefaults.standard.set(suggestions, forKey: "desktop.origins")
            }
            loadIcon(url)
        }
        updateTitle()
        pageLoaded = true
        loading = false
        canGoBack = webView.canGoBack
        canGoForward = webView.canGoForward
    }

    private func loadIcon(_ url: URL) {
        let script = """
        const link = document.querySelector('link[rel~="icon"]')
        if (!link || new URL(link.href).origin !== location.origin) return null
        const img = new Image()
        img.src = link.href
        await img.decode()
        const canvas = document.createElement('canvas')
        canvas.width = canvas.height = 32
        canvas.getContext('2d').drawImage(img, 0, 0, 32, 32)
        return canvas.toDataURL().split(',')[1]
        """
        webView.callAsyncJavaScript(script, arguments: [:], in: nil, in: .defaultClient) { [weak self] result in
            guard let self, !self.closed, self.webView.url == url,
                  case .success(let raw) = result, let value = raw as? String,
                  let bytes = Data(base64Encoded: value) else { return }
            self.favicon = NSImage(data: bytes)
        }
    }

    private func updateTitle() {
        guard !closed else { return }
        let name = webView.title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        title = name.isEmpty ? (webView.url?.host ?? "Browser") : String(name.prefix(80))
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!,
                 withError error: Error) {
        failed(error)
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        failed(error)
    }

    private func failed(_ error: Error) {
        guard (error as NSError).code != NSURLErrorCancelled else {
            if !webView.isLoading { loading = false }
            return
        }
        loading = false
        issue = error.localizedDescription
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        picking = false
        loading = false
        pageLoaded = false
        issue = "Web content stopped. Press Return in the address bar to reopen the page."
    }

    func invalidateSurface() {
        cancelLookup()
        layout = nil
        guides = UserDefaults.standard.bool(forKey: "desktop.showGuides")
        if previewing { preview(nil); previewing = false }
        history = SelectionHistory()
        surfaceID = UUID()
    }

    func cancelLookup() {
        lookup = UUID()
        hoverBusy = false
        queuedHover = nil
        hover = nil
    }

    func endHover() {
        // Leaving the canvas invalidates hover only. A click may still be resolving.
        if hoverBusy { hoverID = UUID() }
        hoverBusy = false
        queuedHover = nil
        hover = nil
    }

    func highlight(_ point: CGPoint, in viewport: CGSize) {
        guard picking, tool != .region else { return }
        guard !hoverBusy else {
            queuedHover = point
            return
        }
        hoverBusy = true
        let request = hoverID
        inspectPoint(point, in: viewport, region: nil, details: false) { [weak self] value in
            guard let self, self.hoverID == request else { return }
            self.hoverBusy = false
            if self.hover != value { self.hover = value }
            if let next = self.queuedHover {
                self.queuedHover = nil
                self.highlight(next, in: viewport)
            }
        }
    }

    var missedTarget: String { "Select a visible element." }

    func sizeChanged(_ size: CGSize) { invalidateSurface() }

    func annotation(tabID: UUID, selection: SurfaceSelection) -> Annotation {
        Annotation(tabID: tabID, surfaceID: surfaceID, selection: selection, origin: webView.url)
    }

    /// Hover returns only geometry. A deliberate selection also enables local layout inspection.
    func inspect(at point: CGPoint, in size: CGSize, region: CGRect?,
                         completion: @escaping (SurfaceSelection?) -> Void) {
        inspectPoint(point, in: size, region: region, details: region == nil, completion: completion)
    }

    private func inspectPoint(_ point: CGPoint, in size: CGSize, region: CGRect?, details: Bool,
                              completion: @escaping (SurfaceSelection?) -> Void) {
        guard !closed, size.width > 0, size.height > 0 else {
            completion(nil)
            return
        }
        let token = lookup
        let script = details ? "const node = document.elementFromPoint(x * innerWidth, y * innerHeight);\n" + Self.describeElement : """
        if (area) return ["region", 0, 0, 0, 0, innerWidth, innerHeight]
        const node = document.elementFromPoint(x * innerWidth, y * innerHeight)
        if (!node) return null
        const rect = node.getBoundingClientRect()
        return [node.localName, rect.left, rect.top, rect.width, rect.height, innerWidth, innerHeight]
        """
        let arguments: [String: Any] = ["x": point.x / size.width, "y": point.y / size.height, "area": region != nil]
        webView.callAsyncJavaScript(script, arguments: arguments, in: nil, in: .defaultClient) { [weak self] result in
            guard let self, self.lookup == token, self.picking, !self.closed else { return }
            if details, case .success(let value) = result {
                completion(self.decodeTarget(value, size: size))
                return
            }
            guard case .success(let value) = result, let fields = value as? [Any],
                  fields.count == 7, let tag = fields.first as? String,
                  let values = Array(fields.dropFirst()) as? [NSNumber] else {
                completion(nil)
                return
            }
            let numbers = values.map { CGFloat($0.doubleValue) }
            if let region {
                let css = CGSize(width: numbers[4], height: numbers[5])
                completion(SurfaceSelection(region: region, viewport: size, sourceSize: css))
            } else {
                completion(SurfaceSelection(tag: tag, geometry: numbers, viewport: size, offset: .zero))
            }
        }
    }
}
