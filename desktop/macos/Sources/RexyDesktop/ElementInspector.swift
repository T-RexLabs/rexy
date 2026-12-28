import RexyClient
import SwiftUI
import WebKit

struct ElementLayout: Decodable {
    let tag: String
    let label: String?
    let geometry: [CGFloat]
    let display, padding, margin, font, color, gap: String
    let children: [[CGFloat]]
    let paddingBox, marginBox: [CGFloat]
    let parent, child: Bool

    func matches(_ selection: SurfaceSelection?) -> Bool {
        guard let selection, selection.tag == tag, geometry.count == 6 else { return false }
        let rect = selection.sourceFrame
        return [rect.minX, rect.minY, rect.width, rect.height] == Array(geometry.prefix(4))
    }
}

extension BrowserModel {
    // All reads run in the isolated client world. Never interpolate selectors or page text into code.
    static let describeElement = """
    if (!node || !node.isConnected) return null
    const box = e => { const r = e.getBoundingClientRect(); return [r.x,r.y,r.width,r.height] }
    const style = getComputedStyle(node)
    const edges = prefix => ['Top','Right','Bottom','Left'].map(edge => parseFloat(style[prefix+edge]) || 0)
    const safe = !node.closest('input,textarea,select,[contenteditable],[role=textbox]') &&
                 !node.querySelector('input,textarea,select,[contenteditable],[role=textbox]')
    const label = safe ? Array.from(node.childNodes).slice(0,12).filter(n => n.nodeType===3)
      .map(n=>n.data.slice(0,64)).join(' ').trim().slice(0,64) : ''
    globalThis.rexyTarget = node
    return JSON.stringify({tag:node.localName,label:label||null,geometry:[...box(node),innerWidth,innerHeight],
      display:style.display,padding:style.padding,margin:style.margin,font:style.fontSize,color:style.color,
      gap:style.gap,children:Array.from(node.children).slice(0,60).map(box),
      paddingBox:edges('padding'),marginBox:edges('margin'),parent:!!node.parentElement,child:!!node.firstElementChild})
    """

    func locate(_ request: String, value: String = "") {
        guard picking else { return }
        cancelLookup()
        issue = nil
        let token = lookup
        let size = webView.bounds.size
        let script = """
        let node = globalThis.rexyTarget
        if (action === 'parent') node = node?.parentElement
        if (action === 'child') node = node?.firstElementChild
        if (action === 'select') {
          const nodes = document.querySelectorAll(selector)
          if (nodes.length !== 1) return null
          node = nodes[0]
          node.scrollIntoView({block:'center',behavior:'instant'})
        }
        """ + "\n" + Self.describeElement
        webView.callAsyncJavaScript(script, arguments: ["action": request, "selector": value],
                                    in: nil, in: .defaultClient) { [weak self] result in
            guard let self, self.picking, self.lookup == token else { return }
            if case .success(let raw) = result, let next = self.decodeTarget(raw, size: size) {
                self.history.record(next)
            } else { self.issue = "Choose one visible target. Refine the selector or pick it directly." }
        }
    }

    func decodeTarget(_ raw: Any?, size: CGSize) -> SurfaceSelection? {
        guard let json = raw as? String,
              let info = try? JSONDecoder().decode(ElementLayout.self, from: Data(json.utf8)),
              var target = SurfaceSelection(tag: info.tag, geometry: info.geometry, viewport: size, offset: .zero)
        else { return nil }
        target.localLabel = info.label
        layout = info
        return target
    }

    func preview(_ selection: SurfaceSelection?) {
        let script = """
        globalThis.rexyAnimation?.cancel()
        globalThis.rexyAnimation = null
        const n = globalThis.rexyTarget
        if (!enabled || !n?.isConnected) return false
        const r = n.getBoundingClientRect()
        if (n.localName !== tag || Math.abs(r.x-x)>1 || Math.abs(r.y-y)>1 ||
            Math.abs(r.width-w)>1 || Math.abs(r.height-h)>1) return false
        const frame = {translate:dx+'px '+dy+'px'}
        if (width > 0) { frame.width=width+'px'; frame.height=height+'px'; frame.boxSizing='border-box' }
        const effect = n.animate([frame,frame], {duration:1000,fill:'both'})
        effect.pause()
        globalThis.rexyAnimation = effect
        return true
        """
        let rect = selection?.sourceFrame ?? .zero
        let delta = selection?.sourceOffset ?? .zero
        let proposed = selection?.proposedSize ?? .zero
        let args: [String: Any] = ["enabled": selection != nil, "tag": selection?.tag ?? "",
           "x": rect.minX, "y": rect.minY, "w": rect.width, "h": rect.height,
           "dx": delta.width, "dy": delta.height, "width": proposed.width, "height": proposed.height]
        let id = UUID()
        previewRequest = id
        if selection != nil { previewing = true }
        webView.callAsyncJavaScript(script, arguments: args, in: nil, in: .defaultClient) { [weak self] result in
            guard let self, self.previewRequest == id else { return }
            if case .success(let raw) = result, raw as? Bool == true { self.previewing = true }
            else {
                self.previewing = false
                if selection != nil { self.issue = "The target changed. Select it again to preview." }
            }
        }
    }
}

struct LayoutGuides: View {
    let info: ElementLayout
    let target: SurfaceSelection

    var body: some View {
        Canvas { context, size in
            let sx = size.width / info.geometry[4]
            let sy = size.height / info.geometry[5]
            let rect = target.bounds
            for (edges, sign, color) in [(info.marginBox, CGFloat(1), FlightDeck.warning),
                                         (info.paddingBox, CGFloat(-1), FlightDeck.success)] where edges.count == 4 {
                let box = CGRect(x: rect.minX - sign * edges[3] * sx, y: rect.minY - sign * edges[0] * sy,
                                 width: rect.width + sign * (edges[1]+edges[3]) * sx,
                                 height: rect.height + sign * (edges[0]+edges[2]) * sy)
                var path = Path(rect)
                path.addRect(box)
                context.fill(path, with: .color(color.opacity(0.26)), style: .init(eoFill: true))
            }
            if info.display.contains("flex") || info.display.contains("grid") {
                for box in info.children where box.count == 4 {
                    let child = CGRect(x: box[0]*sx, y: box[1]*sy, width: box[2]*sx, height: box[3]*sy)
                    context.stroke(Path(child), with: .color(FlightDeck.working), style: StrokeStyle(dash: [4,3]))
                }
            }
        }
        .allowsHitTesting(false)
    }
}

struct LayoutDetails: View {
    let browser: BrowserModel
    let info: ElementLayout
    let selection: SurfaceSelection

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(selection.tag + (info.label.map { " · " + $0 } ?? "")).font(.headline).lineLimit(2)
            Text("display   \(info.display)    gap   \(info.gap)")
            Text("margin    \(info.margin)").foregroundStyle(FlightDeck.warning)
            Text("padding   \(info.padding)").foregroundStyle(FlightDeck.success)
            Text("font      \(info.font)    \(info.color)")
            HStack {
                Button("Parent") { browser.locate("parent") }.disabled(!info.parent)
                Button("First child") { browser.locate("child") }.disabled(!info.child)
                Button(browser.guides ? "Hide guides" : "Show guides") { browser.guides.toggle() }
            }
        }
        .font(.callout.monospaced()).padding(14).frame(width: 350)
    }
}
