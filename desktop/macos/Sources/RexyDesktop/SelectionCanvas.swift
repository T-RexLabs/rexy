import RexyClient
import SwiftUI

struct AnnotationPin: Identifiable {
    let annotation: Annotation
    let number: Int
    let center: CGPoint
    var id: UUID { annotation.id }

    static func layout(_ notes: [Annotation], on surface: UUID, size: CGSize,
                       selected: SurfaceSelection?, rendered: [Int: CGRect] = [:]) -> [AnnotationPin] {
        var pins = [AnnotationPin]()
        for (index, note) in notes.enumerated() {
            guard note.surfaceID == surface, let target = note.selection?.resized(to: size) else { continue }
            let frame: CGRect
            if let id = target.webTargetID {
                frame = rendered[id] ?? (selected?.webTargetID == id ? (selected?.destination ?? target.destination) : target.destination)
            } else {
                frame = target == selected ? target.destination : target.bounds
            }
            guard CGRect(origin: .zero, size: size).intersects(frame) else { continue }
            let x = max(14, min(frame.maxX, size.width - 14))
            let y = max(14, min(frame.minY >= 36 ? frame.minY - 22 : frame.minY + 16, size.height - 14))
            let center = position(near: CGPoint(x: x, y: y), width: size.width, avoiding: pins)
            pins.append(AnnotationPin(annotation: note, number: index + 1, center: center))
        }
        return pins
    }

    // Keep adjacent pins separately clickable when targets share a corner.
    private static func position(near anchor: CGPoint, width: CGFloat, avoiding pins: [AnnotationPin]) -> CGPoint {
        let neighbors = pins.filter { abs($0.center.y - anchor.y) < 27 }
        for step in 0...neighbors.count {
            let offset = CGFloat(step) * 30
            for x in [anchor.x - offset, anchor.x + offset] where x >= 14 && x <= width - 14 {
                if neighbors.allSatisfy({ abs($0.center.x - x) >= 27 }) {
                    return CGPoint(x: x, y: anchor.y)
                }
            }
        }
        return anchor
    }
}

@MainActor
struct SelectionCanvas<Surface: AnnotationSurface>: View {
    @EnvironmentObject private var model: DesktopModel
    let tabID: UUID
    let surface: Surface
    var floatingTools = true
    var previewDrag: ((SurfaceSelection?) -> Void)?
    var previewing = false
    var rendered: [Int: CGRect] = [:]

    private func frame(for target: SurfaceSelection) -> CGRect {
        if drag == nil, let id = target.webTargetID, let frame = rendered[id] { return frame }
        return target.destination
    }
    @GestureState private var drag: DragGesture.Value?
    @FocusState private var focused: Bool
    @State private var cancelled = false
    @State private var measuring = false

    private var browser: BrowserModel? { surface as? BrowserModel }

    var body: some View {
        GeometryReader { proxy in
            ZStack(alignment: .topLeading) {
                Color.clear
                    .contentShape(Rectangle())
                    .gesture(gesture(in: proxy.size))
                    .simultaneousGesture(TapGesture(count: 2).onEnded {
                        guard let current = surface.history.current else { return }
                        if let browser, browser.tool == .select, current.editableText != nil {
                            model.editPageText(browser, tabID: tabID, selection: current)
                        } else { edit(current) }
                    })
                    .onContinuousHover { phase in
                        guard drag == nil else { return }
                        if case .active(let point) = phase {
                            measuring = NSEvent.modifierFlags.contains(.option)
                            surface.highlight(point, in: proxy.size)
                        } else {
                            surface.endHover()
                        }
                    }
                    .focusable()
                    .focused($focused)
                    .focusEffectDisabled()
                    .onKeyPress { handle($0) }
                    .accessibilityLabel("Annotation canvas")
                    .accessibilityHint("V to move, C to comment, R to mark a region, Escape to exit.")
                outlines(in: proxy.size).allowsHitTesting(false)
                if let value = preview, drag == nil, browser?.noteEditor == nil,
                   !model.annotations.contains(where: {
                       $0.surfaceID == surface.surfaceID && $0.selection?.resized(to: proxy.size) == value
                   }) {
                    noteButton(for: value, in: proxy.size)
                }
                pins(in: proxy.size)
                if floatingTools, browser?.noteEditor == nil {
                    let toTop = surface.history.current?.prefersTopPalette(in: proxy.size) == true
                    AnnotationPalette(surface: surface) { focused = true }
                        .padding(.vertical, 24)
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: toTop ? .top : .bottom)
                        .opacity(drag == nil ? 1 : 0)
                        .allowsHitTesting(drag == nil)
                }
                if let browser, drag == nil, !measuring || browser.noteEditor != nil {
                    WebAnnotationOverlay(browser: browser, size: proxy.size, selected: surface.history.current,
                                         rendered: rendered)
                }
            }
            .frame(width: proxy.size.width, height: proxy.size.height, alignment: .topLeading)
            .onAppear {
                focused = true
                // The workspace can be resized while this tab is hidden.
                if let viewport = surface.history.current?.viewport, viewport != proxy.size {
                    surface.sizeChanged(proxy.size)
                }
            }
            .onChange(of: browser?.noteEditor?.id) { if browser?.noteEditor == nil { focused = true } }
            .onChange(of: proxy.size) { surface.sizeChanged(proxy.size) }
            .onChange(of: drag?.translation) {
                guard let previewDrag else { return }
                if let drag, !cancelled, surface.tool == .select,
                   hypot(drag.translation.width, drag.translation.height) >= 4 {
                    previewDrag(preview)
                } else {
                    previewDrag(nil)
                }
            }
            .onChange(of: drag == nil) { if drag == nil { cancelled = false } }
        }
    }

    private func handle(_ key: KeyPress) -> KeyPress.Result {
        if key.modifiers == .command && key.key == "z" {
            surface.undo()
            return .handled
        }
        if key.modifiers == [.command, .shift] && key.characters.lowercased() == "z" {
            surface.redo()
            return .handled
        }
        guard key.modifiers.intersection([.command, .control, .option]).isEmpty else { return .ignored }
        let step: CGFloat = key.modifiers.contains(.shift) ? 10 : 1
        func nudge(_ delta: CGSize) {
            surface.nudge(delta)
            if let value = surface.history.current { stage(value) }
        }
        switch key.key {
        case .escape:
            if browser?.inspecting == true {
                browser?.inspecting = false
            } else if model.review.showingDraft {
                model.review.showingDraft = false
            } else if drag != nil {
                cancelled = true
                previewDrag?(nil)
                surface.cancelLookup()
            } else {
                surface.picking = false
            }
        case "v": surface.tool = .select
        case "c": surface.tool = .comment
        case "r": surface.tool = .region
        case .leftArrow: nudge(CGSize(width: -step, height: 0))
        case .rightArrow: nudge(CGSize(width: step, height: 0))
        case .upArrow: nudge(CGSize(width: 0, height: -step))
        case .downArrow: nudge(CGSize(width: 0, height: step))
        case .return:
            if let value = surface.history.current { edit(value) }
        default: return .ignored
        }
        return .handled
    }

    private func gesture(in size: CGSize) -> some Gesture {
        DragGesture(minimumDistance: 0)
            .updating($drag) { value, state, _ in state = value }
            .onChanged { _ in focused = true }
            .onEnded { value in
                guard !cancelled else { return }
                surface.pick(start: value.startLocation, delta: value.translation, in: size, onMove: stage, comment: edit)
            }
    }

    private func stage(_ value: SurfaceSelection) {
        guard let browser, value.hasChanges, value.webTargetID != nil, tabID == model.tabs.active.id,
              model.attachedNote(on: browser.surfaceID, for: value) == nil else { return }
        model.stageWebChange(browser.annotation(tabID: tabID, selection: value), in: browser)
    }

    private func edit(_ value: SurfaceSelection) {
        model.editNote(model.attachedNote(on: surface.surfaceID, for: value)
            ?? surface.annotation(tabID: tabID, selection: value))
    }

    private var preview: SurfaceSelection? {
        let current = surface.history.current
        guard let drag, !cancelled, surface.tool == .select else { return current }
        let currentOrigin = current.map(surface.movementOrigin)
        if let current = currentOrigin, let corner = current.corner(at: drag.startLocation) {
            return current.resize(corner: corner, by: drag.translation)
        }
        if let current = currentOrigin, !current.isRegion, current.destination.contains(drag.startLocation) {
            return current.moved(by: drag.translation)
        }
        return surface.hover?.moved(by: drag.translation)
    }

    @ViewBuilder
    private func outlines(in size: CGSize) -> some View {
        if let drag, surface.tool == .region, !cancelled {
            let rect = CGRect(origin: drag.startLocation, size: drag.translation)
                .standardized.intersection(CGRect(origin: .zero, size: size))
            if !rect.isNull {
                box(rect, color: FlightDeck.working, dashed: true)
                Text("\(Int(rect.width)) × \(Int(rect.height)) preview pt")
                    .font(FlightDeck.TypeScale.caption.monospaced().weight(.semibold))
                    .padding(5)
                    .foregroundStyle(FlightDeck.background)
                    .background(FlightDeck.working, in: RoundedRectangle(cornerRadius: 4))
                    .offset(x: max(0, min(rect.minX, size.width - 175)), y: max(0, rect.minY - 25))
            }
        } else {
            if drag == nil, let hover = surface.hover, hover.bounds != preview?.bounds,
               hover.bounds != preview?.destination {
                box(hover.bounds, color: FlightDeck.accent.opacity(0.85), dashed: true)
            }
            if let id = model.review.highlightedNote,
               let target = model.annotations.first(where: { $0.id == id && $0.surfaceID == surface.surfaceID })?.selection {
                box(frame(for: target.resized(to: size)), color: FlightDeck.working, dashed: true)
            }
            if let value = preview {
                if measuring, let hover = surface.hover, hover.bounds != value.bounds {
                    let gap = value.gap(to: hover)
                    Text("↔ \(Int(gap.width))   ↕ \(Int(gap.height)) \(value.unit.rawValue)")
                        .font(FlightDeck.TypeScale.caption.monospaced()).padding(5)
                        .background(FlightDeck.background, in: RoundedRectangle(cornerRadius: 4))
                        .offset(x: max(0, min(hover.bounds.minX, size.width - 156)),
                                y: max(0, min(hover.bounds.midY, size.height - 30)))
                }
                if (drag != nil || measuring || !previewing), value.offset != .zero || value.proposedSize != nil {
                    box(value.bounds, color: FlightDeck.working, dashed: true)
                }
                let rect = frame(for: value)
                box(rect, color: FlightDeck.accent)
                if rect.width >= 12, rect.height >= 12 {
                    ForEach(0..<4, id: \.self) { i in
                        Rectangle().fill(FlightDeck.text)
                            .overlay(Rectangle().strokeBorder(FlightDeck.accent, lineWidth: 1.5))
                            .frame(width: 8, height: 8)
                            .position(x: i % 2 == 0 ? rect.minX : rect.maxX,
                                      y: i < 2 ? rect.minY : rect.maxY)
                    }
                }
                if browser == nil || drag != nil || measuring {
                    let move = value.offset == .zero ? "" : "  Δ \(value.delta) \(value.unit.rawValue)"
                    Text(value.tag + move + value.sizeDescription)
                        .font(FlightDeck.TypeScale.caption.monospaced().weight(.semibold))
                        .lineLimit(1)
                        .padding(.horizontal, 6).padding(.vertical, 3)
                        .foregroundStyle(FlightDeck.background)
                        .background(FlightDeck.accent, in: RoundedRectangle(cornerRadius: 4))
                        .frame(maxWidth: size.width, alignment: .leading)
                        .padding(.leading, max(0, min(rect.minX, size.width - 230)))
                        .offset(y: rect.minY >= 27 ? rect.minY - 27 : min(rect.maxY + 5, max(0, size.height - 25)))
                }
            }
        }
    }

    private func box(_ rect: CGRect, color: Color, dashed: Bool = false) -> some View {
        Rectangle()
            .fill(color.opacity(dashed ? 0.08 : 0.025))
            .overlay(Rectangle().stroke(color, style: StrokeStyle(lineWidth: dashed ? 1 : 2, dash: dashed ? [5, 4] : [])))
            .frame(width: rect.width, height: rect.height)
            .offset(x: rect.minX, y: rect.minY)
    }

    private func noteButton(for value: SurfaceSelection, in size: CGSize) -> some View {
        let rect = frame(for: value)
        return Button { edit(value) } label: {
            Image(systemName: "plus.bubble.fill")
                .font(FlightDeck.TypeScale.icon)
                .foregroundStyle(FlightDeck.background)
                .frame(width: 29, height: 29)
                .background(FlightDeck.accent, in: Circle())
                .shadow(radius: 3)
        }
        .buttonStyle(.plain)
        .help("Add note to selection")
        .accessibilityLabel("Add note to selection")
        .position(x: max(16, min(rect.maxX, size.width - 16)),
                  y: max(16, min(rect.maxY + 22, size.height - 16)))
    }

    private func pins(in size: CGSize) -> some View {
        ForEach(AnnotationPin.layout(model.annotations, on: surface.surfaceID, size: size, selected: preview, rendered: rendered)) { pin in
            let shape = UnevenRoundedRectangle(topLeadingRadius: 13, bottomLeadingRadius: 5,
                                               bottomTrailingRadius: 13, topTrailingRadius: 13)
            Button { model.editNote(pin.annotation) } label: {
                Text("\(pin.number)").font(FlightDeck.TypeScale.caption.weight(.medium))
                    .frame(width: 26, height: 26)
                    .foregroundStyle(FlightDeck.background)
                    .background(FlightDeck.accent, in: shape)
                    .overlay(shape.strokeBorder(FlightDeck.text.opacity(0.65)))
                    .shadow(color: .black.opacity(0.2), radius: 3, y: 2)
            }
            .help(pin.annotation.note.isEmpty ? pin.annotation.targetTitle : pin.annotation.note)
            .accessibilityLabel("Edit note \(pin.number), \(pin.annotation.targetTitle)")
            .buttonStyle(.plain)
            .position(pin.center)
        }
    }

}

@MainActor
struct AnnotationPalette<Surface: AnnotationSurface>: View {
    let surface: Surface
    var focusCanvas: () -> Void = {}

    private var separator: some View {
        Rectangle().fill(FlightDeck.text.opacity(0.16)).frame(width: 1, height: 19).padding(.horizontal, 3)
    }

    var body: some View {
        HStack(spacing: 3) {
            ForEach(PickTool.allCases, id: \.self) { tool in
                Button {
                    surface.tool = tool
                    focusCanvas()
                } label: {
                    tool.icon
                        .frame(width: 36, height: 34)
                        .foregroundStyle(surface.tool == tool ? FlightDeck.background : FlightDeck.text)
                        .background(surface.tool == tool ? FlightDeck.accent : .clear,
                                    in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
                }
                .accessibilityLabel(tool.rawValue)
                .help("\(tool.rawValue) (\(tool.shortcut))")
                .accessibilityAddTraits(surface.tool == tool ? .isSelected : [])
            }
            separator
            Button { surface.undo(); focusCanvas() } label: { Image(systemName: "arrow.uturn.backward").frame(width: 36, height: 34).contentShape(Rectangle()) }
                .disabled(!surface.history.canUndo).accessibilityLabel("Undo selection or change")
                .help("Undo selection or change (⌘Z)")
            Button { surface.redo(); focusCanvas() } label: { Image(systemName: "arrow.uturn.forward").frame(width: 36, height: 34).contentShape(Rectangle()) }
                .disabled(!surface.history.canRedo).accessibilityLabel("Redo selection or change")
                .help("Redo selection or change (⇧⌘Z)")
            separator
            if let browser = surface as? BrowserModel {
                let available = browser.history.current == nil || browser.layout?.inFlow == true
                let enabled = available && browser.spacingEnabled
                Button {
                    browser.toggleSpacing()
                    focusCanvas()
                } label: {
                    Text("Make room").font(FlightDeck.TypeScale.secondary)
                        .padding(.horizontal, 7).frame(height: 34)
                        .foregroundStyle(enabled ? FlightDeck.background : FlightDeck.text)
                        .background(enabled ? FlightDeck.accent : .clear,
                                    in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
                }
                .accessibilityAddTraits(enabled ? .isSelected : [])
                .help(available ? "Shift nearby items to avoid overlap in a stack or row. Turn off to move freely."
                                : "This selection moves freely. Make room needs a stack or a single row.")
                .disabled(!available)
            } else {
                Button { surface.picking = false } label: { Image(systemName: "xmark").frame(width: 36, height: 34).contentShape(Rectangle()) }
                    .accessibilityLabel("Exit annotation mode")
                    .help("Exit annotation mode")
            }
        }
        .buttonStyle(ControlStyle())
        .padding(6)
        .font(FlightDeck.TypeScale.icon)
        .background(FlightDeck.field.opacity(0.97), in: RoundedRectangle(cornerRadius: FlightDeck.Radius.palette))
        .overlay(RoundedRectangle(cornerRadius: FlightDeck.Radius.palette).stroke(FlightDeck.line.opacity(0.55)))
        .shadow(color: .black.opacity(0.28), radius: 12, y: 5)
    }
}
