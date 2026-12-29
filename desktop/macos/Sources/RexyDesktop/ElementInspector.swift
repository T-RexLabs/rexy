import RexyClient
import SwiftUI
import WebKit

/// Presentation only. Hover must never register a target, read its text or disturb a preview.
struct WebAppearance: Decodable {
    let family, size, color, weight, display, gap, direction: String
    let nearby: [[CGFloat]]

    static let script = """
    const appearance = node => {
      const style = getComputedStyle(node)
      const pixels = value => value.replace(/[0-9.]+px/g, x => Math.round(parseFloat(x)*10)/10+'px')
      const rgb = style.color.match(/^rgb\\((\\d+), (\\d+), (\\d+)\\)$/)
      const color = rgb ? '#'+rgb.slice(1).map(x => Number(x).toString(16).padStart(2,'0')).join('').toUpperCase() : style.color
      const family = style.fontFamily.split(',')[0].replace(/["']/g,'').trim().slice(0,60)
      const nearby = [node.previousElementSibling, node.nextElementSibling].filter(Boolean).map(s => {
        const r=s.getBoundingClientRect()
        return [r.x/innerWidth,r.y/innerHeight,r.width/innerWidth,r.height/innerHeight]
      })
      return {family:family === '-apple-system' ? 'System' : family, size:pixels(style.fontSize),
        weight:style.fontWeight,color,display:style.display,direction:style.flexDirection,gap:pixels(style.gap),nearby}
    }
    """
}

struct ElementLayout: Decodable {
    let id: Int
    let tag: String
    let label, editableText: String?
    let geometry: [CGFloat]
    let padding, margin: String
    let appearance: WebAppearance
    var display: String { appearance.display }
    let children: [[CGFloat]]
    let paddingBox, marginBox: [CGFloat]
    let parent, child: Bool

    func selection(in size: CGSize) -> SurfaceSelection? {
        var target = SurfaceSelection(tag: tag, geometry: geometry, viewport: size, offset: .zero)
        target?.localLabel = label
        target?.editableText = editableText
        target?.webTargetID = id
        return target
    }

    func matches(_ selection: SurfaceSelection?) -> Bool {
        guard let selection, selection.tag == tag, geometry.count == 6 else { return false }
        let rect = selection.sourceFrame
        return [rect.minX, rect.minY, rect.width, rect.height] == Array(geometry.prefix(4))
    }
}

extension BrowserModel {
    // Keep the original text node. A page update takes precedence over our preview.
    private static let textPreview = """
    const edits = globalThis.rexyTextEdits ??= new Map()
    const plainText = e => {
      if (!e.matches('h1,h2,h3,h4,h5,h6,p,span,a,button,strong,em,b,i,small,label,li,div,blockquote,figcaption,td,th') ||
          e.closest('input,textarea,select,[contenteditable],[role=textbox],[role=searchbox],[aria-hidden=true]') ||
          e.isContentEditable || e.childNodes.length !== 1 || e.firstChild.nodeType !== Node.TEXT_NODE) return null
      const value = e.firstChild.data
      return value.length <= 1024 && value.trim() ? value : null
    }
    const restoreText = () => {
      for (const {node,original,replacement} of edits.values()) {
        if (node.data === replacement) node.data = original
      }
    }
    """

    // All reads run in the isolated client world. Never interpolate selectors or page text into code.
    static let describeElement = "const batch = false\n" + measureElements

    private static let measureElements = WebAppearance.script + "\n" + textPreview + "\n" + """
    // Hit-test the displayed page, then measure in original coordinates. Re-selecting
    // the animated node must not turn its temporary location into a new baseline.
    const previews = globalThis.rexyAnimations ?? new Map()
    const targets = globalThis.rexyTargets ??= new Map()
    const ids = globalThis.rexyIDs ??= new WeakMap()
    const describe = node => {
      if (!node?.isConnected) return null
      if (!ids.has(node)) ids.set(node, globalThis.rexyLastID = (globalThis.rexyLastID || 0) + 1)
      const id = ids.get(node)
      // Keep connected nodes alive while WebKit detaches a tab.
      targets.delete(id)
      targets.set(id, node)
      if (targets.size > 101) {
        for (const key of targets.keys()) {
          if (key !== id && !previews.has(key) && !edits.has(key)) { targets.delete(key); break }
        }
      }
      const box = e => { const r = e.getBoundingClientRect(); return [r.x,r.y,r.width,r.height] }
      const style = getComputedStyle(node)
      const edges = prefix => ['Top','Right','Bottom','Left'].map(edge => parseFloat(style[prefix+edge]) || 0)
      const safe = !node.closest('input,textarea,select,[contenteditable],[role=textbox]') &&
                   !node.querySelector('input,textarea,select,[contenteditable],[role=textbox]')
      // Avoid ending a label with half a surrogate pair, which breaks JSON decoding.
      const clip = (text, limit) => text.slice(0, limit).replace(/[\\uD800-\\uDBFF]$/, '').trimEnd()
      const sample = safe ? Array.from(node.childNodes).slice(0,12).filter(n => n.nodeType===3)
        .map(n => clip(n.data, 65)).join(' ').trim() : ''
      const label = sample.length > 64 ? clip(sample, 63) + '…' : sample
      return JSON.stringify({id,tag:node.localName,label:label||null,editableText:safe ? plainText(node) : null,geometry:[...box(node),innerWidth,innerHeight],
        appearance:appearance(node),padding:style.padding,margin:style.margin,
        children:Array.from(node.children).slice(0,60).map(box),
        paddingBox:edges('padding'),marginBox:edges('margin'),parent:!!node.parentElement,child:!!node.firstElementChild})
    }
    for (const effect of previews.values()) effect.cancel()
    restoreText()
    try {
      return batch ? handles.map(id => describe(targets.get(id))) : describe(node)
    } finally {
      for (const {node,original,replacement} of edits.values()) {
        if (node.isConnected && node.data === original) node.data = replacement
      }
      for (const effect of previews.values()) effect.pause()
    }
    """

    func locate(_ request: String, value: String = "") {
        guard picking else { return }
        cancelLookup()
        issue = nil
        let token = lookup
        let size = webView.bounds.size
        let script = """
        let node = globalThis.rexyTargets?.get(currentID)
        if (action === 'parent') node = node?.parentElement
        if (action === 'child') node = node?.firstElementChild
        if (action === 'select') {
          const nodes = document.querySelectorAll(selector)
          if (nodes.length !== 1) return null
          node = nodes[0]
          node.scrollIntoView({block:'center',behavior:'instant'})
        }
        """ + "\n" + Self.describeElement
        webView.callAsyncJavaScript(script, arguments: ["action": request, "selector": value,
                                          "currentID": history.current?.webTargetID ?? 0],
                                    in: nil, in: .defaultClient) { [weak self] result in
            guard let self, self.picking, self.lookup == token else { return }
            if case .success(let raw) = result, let next = self.decodeTarget(raw, size: size) {
                self.history.record(next)
            } else if self.issue == nil {
                self.issue = "Choose one visible target. Refine the selector or pick it directly."
            }
        }
    }

    func decodeTarget(_ raw: Any?, size: CGSize) -> SurfaceSelection? {
        guard let json = raw as? String,
              let info = try? JSONDecoder().decode(ElementLayout.self, from: Data(json.utf8)),
              let target = info.selection(in: size)
        else { return nil }
        // Preserve the inspector's existing handle budget. Never silently
        // discard an earlier proposal to display a new one.
        guard history.placements[info.id] != nil || history.placements.count < 100 else {
            issue = "This preview has 100 moved elements. Finish a group before adding another."
            return nil
        }
        layouts.removeAll { $0.id == info.id }
        layouts.append(info)
        if layouts.count > 101, let index = layouts.firstIndex(where: { history.placements[$0.id] == nil && $0.id != info.id }) {
            layouts.remove(at: index)
        }
        if let placement = history.placements[info.id], info.matches(placement),
           placement.editableText == info.editableText { return placement }
        return target
    }

    // Panel changes cause a real WebKit reflow. Resolve only the retained nodes
    // after layout, never a new element at an old pointer location.
    func remeasureTargets(in size: CGSize) {
        let token = lookup
        let script = """
        // SwiftUI can announce the new panel size before WebKit resizes its page.
        // A rendering frame alone does not guarantee that the two sizes agree.
        const fits = () => Math.abs(innerWidth - width) <= 1 && Math.abs(innerHeight - height) <= 1
        if (!fits()) {
          await new Promise(resolve => {
            const finish = () => {
              removeEventListener('resize', check)
              clearTimeout(timer)
              resolve()
            }
            const check = () => { if (fits()) finish() }
            const timer = setTimeout(finish, 750)
            addEventListener('resize', check)
          })
          if (!fits()) return null
        }
        const batch = true
        \(Self.measureElements)
        """
        let retained = layouts
        let arguments: [String: Any] = ["handles": retained.map(\.id),
                                        "width": size.width / webView.pageZoom,
                                        "height": size.height / webView.pageZoom]
        webView.callAsyncJavaScript(script, arguments: arguments,
                                    in: nil, in: .defaultClient) { [weak self] result in
            guard let self, self.picking, self.lookup == token else { return }
            guard case .success(let raw) = result, let descriptions = raw as? [Any],
                  descriptions.count == retained.count else {
                self.invalidateSurface()
                return
            }
            var measured = [ElementLayout]()
            var targets = [Int: SurfaceSelection]()
            for (old, description) in zip(retained, descriptions) {
                guard let json = description as? String,
                      let info = try? JSONDecoder().decode(ElementLayout.self, from: Data(json.utf8)),
                      info.id == old.id, info.tag == old.tag, info.label == old.label,
                      info.editableText == old.editableText, let target = info.selection(in: size) else { continue }
                measured.append(info)
                targets[info.id] = target
            }
            guard let updated = self.history.remeasured(using: targets) else {
                self.invalidateSurface()
                return
            }
            self.layouts = measured
            let surviving = Set(targets.keys)
            self.stagedTargets.formIntersection(surviving)
            self.targetsChanged?(surviving, size)
            if let editor = self.noteEditor, updated.current == nil || editor.pin.selection?.webTargetID != updated.current?.webTargetID {
                self.noteEditor = nil
            }
            self.history = updated
            for (id, value) in targets where updated.placements[id] == nil {
                self.placementChanged?(value)
            }
        }
    }

    /// Gesture frames are transient. Only the release records a change in history.
    func previewDrag(_ selection: SurfaceSelection?) {
        guard let selection, layout?.matches(selection) == true,
              selection.webTargetID == history.current?.webTargetID else {
            guard let restore = dragRestore else { return }
            dragRestore = nil
            preview(restore ? history.current : nil)
            return
        }
        if dragRestore == nil { dragRestore = previewing }
        preview(selection)
    }

    func preview(_ selection: SurfaceSelection?) {
        var placements = history.placements
        let active = history.current?.webTargetID
        if let active {
            if let selection, selection.webTargetID == active,
               selection.hasChanges {
                placements[active] = selection
            } else {
                placements[active] = nil
            }
        }
        let frames: [[String: Any]] = placements.map { id, target in
            let rect = target.sourceFrame
            let delta = target.sourceOffset
            let size = target.proposedSize ?? .zero
            var frame: [String: Any] = ["id": id, "tag": target.tag,
                    "x": rect.minX, "y": rect.minY, "w": rect.width, "h": rect.height,
                    "dx": delta.width, "dy": delta.height, "width": size.width, "height": size.height]
            if let text = target.replacementText, let original = target.editableText {
                frame["text"] = text
                frame["original"] = original
            }
            return frame
        }
        let id = UUID()
        previewRequest = id
        previewing = active.map { placements[$0] != nil } ?? false
        webView.callAsyncJavaScript(Self.applyPlacements, arguments: ["frames": frames],
                                    in: nil, in: .defaultClient) { [weak self] result in
            guard let self, self.previewRequest == id else { return }
            guard case .success(let raw) = result, let boxes = raw as? [[NSNumber]] else {
                self.previewFrames = [:]
                self.previewing = false
                if !frames.isEmpty { self.issue = "Could not preview the selected elements." }
                return
            }
            var rendered = [Int: CGRect]()
            for box in boxes where box.count == 5 {
                rendered[box[0].intValue] = CGRect(x: box[1].doubleValue, y: box[2].doubleValue,
                                                   width: box[3].doubleValue, height: box[4].doubleValue)
            }
            self.previewFrames = rendered
            self.previewing = active.map { rendered[$0] != nil } ?? false
            if rendered.count != frames.count { self.issue = "The target changed. Select it again to preview." }
        }
    }

    // Validate every original rectangle before any resize can change sibling
    // layout. Size the group first, then position parents before their children.
    private static let applyPlacements = textPreview + "\n" + """
    restoreText()
    edits.clear()
    const previews = globalThis.rexyAnimations ??= new Map()
    for (const effect of previews.values()) effect.cancel()
    previews.clear()
    const targets = []
    for (const p of frames) {
      const n = globalThis.rexyTargets?.get(p.id)
      if (!n?.isConnected || n.localName !== p.tag) continue
      const r = n.getBoundingClientRect()
      if (Math.abs(r.x-p.x)>1 || Math.abs(r.y-p.y)>1 ||
          Math.abs(r.width-p.w)>1 || Math.abs(r.height-p.h)>1) continue
      if (p.text != null && plainText(n) !== p.original) continue
      targets.push({n,p})
    }
    targets.sort((a,b) => a.n.compareDocumentPosition(b.n) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1)
    for (const entry of targets) {
      const {n,p} = entry
      if (p.text != null) {
        const node = n.firstChild
        edits.set(p.id, {node,original:p.original,replacement:p.text})
        node.data = p.text
        if (!p.dx && !p.dy && !p.width) continue
      }
      const frame = entry.frame = {translate:'0px 0px'}
      if (p.width > 0) {
        frame.width=p.width+'px'
        frame.height=p.height+'px'
        frame.boxSizing='border-box'
      }
      const effect = n.animate([frame,frame], {duration:1000,fill:'both'})
      effect.pause()
      previews.set(p.id, effect)
    }
    for (const {n,p,frame} of targets) {
      if (!frame) continue
      const base = n.getBoundingClientRect()
      frame.translate = (p.x + p.dx - base.x)+'px '+(p.y + p.dy - base.y)+'px'
      previews.get(p.id).effect.setKeyframes([frame,frame])
    }
    return targets.map(({n,p}) => {
      const r = n.getBoundingClientRect()
      return [p.id, r.x/innerWidth, r.y/innerHeight, r.width/innerWidth, r.height/innerHeight]
    })
    """

}

struct LayoutGuides: View {
    let info: ElementLayout
    let target: SurfaceSelection
    let previewing: Bool

    var body: some View {
        Canvas { context, size in
            let sx = size.width / info.geometry[4]
            let sy = size.height / info.geometry[5]
            let rect = previewing ? target.destination : target.bounds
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
                    let child = CGRect(x: box[0]*sx + rect.minX - target.bounds.minX,
                                       y: box[1]*sy + rect.minY - target.bounds.minY,
                                       width: box[2]*sx, height: box[3]*sy)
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
            Text(selection.tag + (info.label.map { " · " + $0 } ?? "")).font(FlightDeck.TypeScale.label).lineLimit(2)
            Text("display   \(info.display)    gap   \(info.appearance.gap)")
            Text("margin    \(info.margin)").foregroundStyle(FlightDeck.warning)
            Text("padding   \(info.padding)").foregroundStyle(FlightDeck.success)
            Text("font      \(info.appearance.family)  \(info.appearance.size)  \(info.appearance.weight)")
            Text("color     \(info.appearance.color)")
            HStack {
                Button("Parent") { browser.locate("parent") }.disabled(!info.parent)
                Button("First child") { browser.locate("child") }.disabled(!info.child)
                Button(browser.guides ? "Hide guides" : "Show guides") { browser.guides.toggle() }
            }
        }
        .font(FlightDeck.TypeScale.code).padding(14).frame(width: 350)
        .onExitCommand { browser.inspecting = false }
    }
}
