import SwiftUI
import WebKit

@MainActor
final class BrowserModel: NSObject, ObservableObject, WKNavigationDelegate {
    struct Selection {
        let bounds: CGRect
        let offset: CGSize
        let summary: String
    }

    let webView: WKWebView
    @Published var address = "http://localhost:3000"
    @Published var picking = false
    @Published var selection: Selection?
    @Published var issue: String?
    @Published var pageLoaded = false
    @Published var canGoBack = false
    @Published var canGoForward = false
    private var generation = UUID()

    override init() {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        webView = WKWebView(frame: .zero, configuration: configuration)
        super.init()
        webView.navigationDelegate = self
    }

    func navigate() {
        let value = address.trimmingCharacters(in: .whitespacesAndNewlines)
        let location = value.contains("://") ? value : "https://" + value
        guard let url = URL(string: location),
              let scheme = url.scheme, ["http", "https"].contains(scheme),
              url.host != nil, url.user == nil, url.password == nil else {
            issue = "Enter an HTTP or HTTPS address without credentials."
            return
        }
        issue = nil
        webView.load(URLRequest(url: url))
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        let scheme = action.request.url?.scheme ?? ""
        decisionHandler(["http", "https", "about"].contains(scheme) ? .allow : .cancel)
    }

    func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
        clearSelection()
        picking = false
        pageLoaded = false
        issue = nil
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        address = webView.url?.absoluteString ?? address
        pageLoaded = true
        canGoBack = webView.canGoBack
        canGoForward = webView.canGoForward
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!,
                 withError error: Error) {
        issue = error.localizedDescription
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        issue = error.localizedDescription
    }

    func clearSelection() {
        generation = UUID()
        selection = nil
    }

    func select(_ gesture: DragGesture.Value, viewport: CGSize) {
        clearSelection()
        let token = generation
        let start = gesture.startLocation
        let delta = gesture.translation
        // The script can return geometry and a tag only. No page text or form values cross the bridge.
        let script = """
        const node = document.elementFromPoint(x, y)
        if (!node) return null
        const rect = node.getBoundingClientRect()
        return [node.localName, rect.left, rect.top, rect.width, rect.height, innerWidth, innerHeight]
        """
        webView.callAsyncJavaScript(
            script, arguments: ["x": start.x, "y": start.y], in: nil, in: .defaultClient
        ) { [weak self] result in
            guard let self, self.generation == token, self.picking else { return }
            guard case .success(let value) = result, let fields = value as? [Any],
                  fields.count == 7, let tag = fields.first as? String,
                  tag.range(of: "^[a-z][a-z0-9-]{0,40}$", options: .regularExpression) != nil,
                  let values = Array(fields.dropFirst()) as? [NSNumber] else {
                self.issue = "No element found. Select another point."
                return
            }
            let numbers = values.map { CGFloat($0.doubleValue) }
            let bounds = CGRect(x: numbers[0], y: numbers[1], width: numbers[2], height: numbers[3])
            let frame = numbers.prefix(4).map { String(Int($0.rounded())) }.joined(separator: ", ")
            let size = "\(Int(viewport.width)) × \(Int(viewport.height))"
            let move = "Proposed offset (\(Int(delta.width.rounded())), \(Int(delta.height.rounded())))"
            self.issue = nil
            self.selection = Selection(
                bounds: bounds, offset: delta,
                summary: "Web <\(tag)> in \(size) · x, y, width, height (\(frame)). \(move) px."
            )
        }
    }
}

private struct WebContent: NSViewRepresentable {
    let webView: WKWebView
    func makeNSView(context: Context) -> WKWebView { webView }
    func updateNSView(_ view: WKWebView, context: Context) {}
}

struct BrowserPane: View {
    @ObservedObject var browser: BrowserModel
    @EnvironmentObject private var model: DesktopModel

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Button { browser.webView.goBack() } label: { Image(systemName: "chevron.left") }
                    .disabled(!browser.canGoBack)
                    .help("Back")
                Button { browser.webView.goForward() } label: { Image(systemName: "chevron.right") }
                    .disabled(!browser.canGoForward)
                    .help("Forward")
                TextField("Website address", text: $browser.address)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit { browser.navigate() }
                Button("Go") { browser.navigate() }
                Button {
                    browser.clearSelection()
                    browser.picking.toggle()
                } label: {
                    Label("Annotate", systemImage: "cursorarrow.rays")
                        .foregroundStyle(browser.picking ? FlightDeck.accent : FlightDeck.text)
                }
                .disabled(!browser.pageLoaded)
            }
            .padding(10)
            if let issue = browser.issue {
                Text(issue).foregroundStyle(FlightDeck.warning).padding(10)
            }

            ZStack {
                WebContent(webView: browser.webView)
                if !browser.pageLoaded {
                    ContentUnavailableView("Open your development site", systemImage: "globe",
                        description: Text("Enter a URL above, then choose Annotate to select or drag an element."))
                        .background(FlightDeck.field)
                } else if browser.picking {
                    selectionOverlay
                }
            }
            .clipped()
            if let selection = browser.selection {
                HStack {
                    Text(selection.summary).font(.caption.monospaced())
                    Spacer()
                    Button("Attach to chat") {
                        model.attachment = selection.summary
                        browser.clearSelection()
                        browser.picking = false
                    }
                    .disabled(model.sessionID == nil || model.sending)
                    Button("Clear") { browser.clearSelection() }
                }
                .padding()
            }
        }
    }

    private var selectionOverlay: some View {
        GeometryReader { proxy in
            ZStack(alignment: .topLeading) {
                Color.clear
                if let selection = browser.selection {
                    let rect = selection.bounds
                    Rectangle()
                        .stroke(FlightDeck.accent, lineWidth: 2)
                        .frame(width: rect.width, height: rect.height)
                        .offset(x: rect.minX, y: rect.minY)
                    if selection.offset != .zero {
                        Rectangle()
                            .stroke(FlightDeck.working, style: StrokeStyle(lineWidth: 2, dash: [6]))
                            .frame(width: rect.width, height: rect.height)
                            .offset(x: rect.minX + selection.offset.width, y: rect.minY + selection.offset.height)
                    }
                }
            }
            .contentShape(Rectangle())
            .gesture(DragGesture(minimumDistance: 0).onEnded {
                browser.select($0, viewport: proxy.size)
            })
        }
    }
}
