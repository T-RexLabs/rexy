import WebKit

/// Store the viewport and a vertical CSS offset, never DOM content or form values.
/// The address is already kept separately in SavedTab without a query or fragment.
struct BrowserPosition: Codable, Equatable {
    static let zoomLevels = [75, 90, 100, 110, 125, 150]
    let width: String
    let zoom: Int
    let top: Int?
}

/// An isolated main-frame listener reports only the last position after a scroll.
/// Do not publish scroll events to the SwiftUI view tree.
@MainActor
final class BrowserScroll: NSObject, WKScriptMessageHandler {
    private var current: (url: URL, top: Int)?
    private var pending: (url: URL, top: Int)?

    func install(_ controller: WKUserContentController) {
        controller.add(self, contentWorld: .defaultClient, name: "readingPosition")
        controller.addUserScript(WKUserScript(source: """
            (() => {
              let timer
              addEventListener("scroll", () => {
                clearTimeout(timer)
                timer = setTimeout(() => {
                  if (!location.search && !location.hash)
                    webkit.messageHandlers.readingPosition.postMessage(Math.round(scrollY))
                }, 100)
              }, {passive: true})
            })()
            """, injectionTime: .atDocumentStart, forMainFrameOnly: true, in: .defaultClient))
    }

    private func clean(_ url: URL) -> Bool {
        BrowserModel.allowed(url) && url.query == nil && url.fragment == nil
    }

    func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
        guard message.frameInfo.isMainFrame, let url = message.webView?.url, clean(url),
              message.frameInfo.request.url == url, let top = message.body as? Int else { return }
        current = (url, max(0, top))
    }

    func top(for url: URL?) -> Int? {
        guard let url, let saved = current ?? pending, saved.url == url else { return nil }
        return saved.top
    }

    func prepare(_ top: Int?, address: String) {
        guard let top, top > 0, let url = URL(string: address), clean(url) else { return }
        pending = (url, top)
    }

    func started() { current = nil }

    func restore(in web: WKWebView) {
        defer { pending = nil }
        guard let pending, pending.url == web.url else { return }
        web.callAsyncJavaScript("""
            if (location.href === address && scrollY === 0 && !globalThis.rexyHasInput)
              scrollTo({top, behavior: 'instant'})
            """, arguments: ["address": pending.url.absoluteString, "top": pending.top],
            in: nil, in: .defaultClient, completionHandler: nil)
    }
}

extension BrowserModel {
    var position: BrowserPosition {
        BrowserPosition(width: width.rawValue, zoom: zoom,
                        top: scroll.top(for: webView.url ?? URL(string: address)))
    }

    func restorePosition(_ saved: BrowserPosition) {
        width = PreviewWidth(rawValue: saved.width) ?? .desktop
        if BrowserPosition.zoomLevels.contains(saved.zoom) { zoom = saved.zoom }
        scroll.prepare(saved.top, address: address)
    }
}
