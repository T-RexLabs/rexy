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

enum PickTool: String, CaseIterable {
    case select = "Select and move", comment = "Comment", region = "Draw region"

    var symbol: String {
        switch self {
        case .select: "cursorarrow"
        case .comment: "bubble.left"
        case .region: "viewfinder"
        }
    }
}

@MainActor
@Observable
final class BrowserModel: NSObject, WKNavigationDelegate {
    let webView: WKWebView
    var address = "http://localhost:3000"
    var title = "Browser"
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
    private(set) var hover: WebSelection?
    private(set) var history = SelectionHistory()
    private var lookup = UUID()
    private var hoverBusy = false
    private var closed = false
    private var titleObservation: NSKeyValueObservation?

    init(store: WKWebsiteDataStore) {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = store
        webView = WKWebView(frame: .zero, configuration: config)
        super.init()
        webView.navigationDelegate = self
        // WebKit can deliver the first title after didFinish. Client-side routes can change it again.
        titleObservation = webView.observe(\.title, options: [.new]) { [weak self] _, _ in
            Task { @MainActor [weak self] in
                self?.updateTitle()
            }
        }
    }

    func close() {
        closed = true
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
        loading = true
        issue = nil
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        address = webView.url?.absoluteString ?? address
        updateTitle()
        pageLoaded = true
        loading = false
        canGoBack = webView.canGoBack
        canGoForward = webView.canGoForward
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
        guard (error as NSError).code != NSURLErrorCancelled else { return }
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
        history = SelectionHistory()
        surfaceID = UUID()
    }

    func cancelLookup() {
        lookup = UUID()
        hoverBusy = false
        hover = nil
    }

    func undo() {
        cancelLookup()
        history.undo()
    }

    func redo() {
        cancelLookup()
        history.redo()
    }

    func nudge(_ delta: CGSize) {
        guard let current = history.current else { return }
        cancelLookup()
        history.record(current.moved(by: delta))
    }

    func highlight(_ point: CGPoint, in viewport: CGSize) {
        guard picking, !hoverBusy, tool != .region else { return }
        hoverBusy = true
        inspect(at: point, in: viewport, region: nil) { [weak self] value in
            self?.hoverBusy = false
            self?.hover = value
        }
    }

    func pick(start: CGPoint, delta: CGSize, in viewport: CGSize, comment: @escaping (WebSelection) -> Void) {
        guard picking, !closed else { return }
        cancelLookup()
        issue = nil
        let moved = hypot(delta.width, delta.height) >= 4
        if moved, tool == .select, let value = history.current, !value.isRegion,
           value.destination.contains(start) {
            history.record(value.moved(by: delta))
            return
        }
        let region = tool == .region ? CGRect(origin: start, size: delta) : nil
        inspect(at: start, in: viewport, region: region) { [weak self] result in
            guard let self else { return }
            guard let result else {
                self.issue = region == nil ? "Select a visible element." : "Draw a region at least 5 points wide and high."
                return
            }
            if self.tool == .select && moved {
                self.history.record(result.moved(by: delta))
            } else {
                self.history.record(result)
            }
            if self.tool != .select { comment(result) }
        }
    }

    /// The isolated world returns only geometry and the local tag. No message handler is exposed.
    private func inspect(at point: CGPoint, in size: CGSize, region: CGRect?,
                         completion: @escaping (WebSelection?) -> Void) {
        guard size.width > 0, size.height > 0 else {
            completion(nil)
            return
        }
        let token = lookup
        let script = """
        if (area) return ["region", 0, 0, 0, 0, innerWidth, innerHeight]
        const node = document.elementFromPoint(x * innerWidth, y * innerHeight)
        if (!node) return null
        const rect = node.getBoundingClientRect()
        return [node.localName, rect.left, rect.top, rect.width, rect.height, innerWidth, innerHeight]
        """
        let arguments: [String: Any] = ["x": point.x / size.width, "y": point.y / size.height, "area": region != nil]
        webView.callAsyncJavaScript(script, arguments: arguments, in: nil, in: .defaultClient) { [weak self] result in
            guard let self, self.lookup == token, self.picking, !self.closed else { return }
            guard case .success(let value) = result, let fields = value as? [Any],
                  fields.count == 7, let tag = fields.first as? String,
                  let values = Array(fields.dropFirst()) as? [NSNumber] else {
                completion(nil)
                return
            }
            let numbers = values.map { CGFloat($0.doubleValue) }
            if let region {
                let css = CGSize(width: numbers[4], height: numbers[5])
                completion(WebSelection(region: region, viewport: size, cssSize: css))
            } else {
                completion(WebSelection(tag: tag, geometry: numbers, viewport: size, offset: .zero))
            }
        }
    }
}
