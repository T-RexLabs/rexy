import RexyClient
import SwiftUI

@MainActor
struct SelectionCanvas<Surface: AnnotationSurface>: View {
    @EnvironmentObject private var model: DesktopModel
    let tabID: UUID
    let surface: Surface
    var floatingTools = true
    @GestureState private var drag: DragGesture.Value?
    @FocusState private var focused: Bool
    @State private var cancelled = false
    @State private var measuring = false

    var body: some View {
        GeometryReader { proxy in
            ZStack(alignment: .topLeading) {
                Color.clear
                    .contentShape(Rectangle())
                    .gesture(gesture(in: proxy.size))
                    .simultaneousGesture(TapGesture(count: 2).onEnded {
                        if let current = surface.history.current { edit(current) }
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
                if let value = preview, drag == nil,
                   !model.annotations.contains(where: {
                       $0.surfaceID == surface.surfaceID && $0.selection?.resized(to: proxy.size) == value
                   }) {
                    noteButton(for: value, in: proxy.size)
                }
                pins(in: proxy.size)
                if floatingTools {
                    let toTop = surface.history.current?.prefersTopPalette(in: proxy.size) == true
                    AnnotationPalette(surface: surface) { focused = true }
                        .padding(.vertical, 12)
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: toTop ? .top : .bottom)
                        .opacity(drag == nil ? 1 : 0)
                        .allowsHitTesting(drag == nil)
                }
            }
            .frame(width: proxy.size.width, height: proxy.size.height, alignment: .topLeading)
            .onAppear { focused = true }
            .onChange(of: proxy.size) { surface.sizeChanged(proxy.size) }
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
        switch key.key {
        case .escape:
            if drag != nil {
                cancelled = true
                surface.cancelLookup()
            } else {
                surface.picking = false
            }
        case "v": surface.tool = .select
        case "c": surface.tool = .comment
        case "r": surface.tool = .region
        case .leftArrow: surface.nudge(CGSize(width: -step, height: 0))
        case .rightArrow: surface.nudge(CGSize(width: step, height: 0))
        case .upArrow: surface.nudge(CGSize(width: 0, height: -step))
        case .downArrow: surface.nudge(CGSize(width: 0, height: step))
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
                surface.pick(start: value.startLocation, delta: value.translation, in: size, comment: edit)
            }
    }

    private func edit(_ value: SurfaceSelection) {
        model.editor = surface.annotation(tabID: tabID, selection: value)
    }

    private var preview: SurfaceSelection? {
        let current = surface.history.current
        guard let drag, !cancelled, surface.tool == .select else { return current }
        if let current, let corner = current.corner(at: drag.startLocation) {
            return current.resize(corner: corner, by: drag.translation)
        }
        if let current, !current.isRegion, current.destination.contains(drag.startLocation) {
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
                    .font(.caption.monospaced().bold())
                    .padding(5)
                    .foregroundStyle(FlightDeck.background)
                    .background(FlightDeck.working, in: RoundedRectangle(cornerRadius: 4))
                    .offset(x: max(0, min(rect.minX, size.width - 175)), y: max(0, rect.minY - 25))
            }
        } else {
            if drag == nil, let hover = surface.hover, hover.bounds != preview?.bounds {
                box(hover.bounds, color: FlightDeck.working.opacity(0.7))
            }
            if let value = preview {
                if measuring, let hover = surface.hover, hover.bounds != value.bounds {
                    let gap = value.gap(to: hover)
                    Text("↔ \(Int(gap.width))   ↕ \(Int(gap.height)) \(value.unit.rawValue)")
                        .font(.caption.monospaced()).padding(5)
                        .background(FlightDeck.background, in: RoundedRectangle(cornerRadius: 4))
                        .offset(x: max(0, min(hover.bounds.minX, size.width - 156)),
                                y: max(0, min(hover.bounds.midY, size.height - 30)))
                }
                if value.offset != .zero || value.proposedSize != nil {
                    box(value.bounds, color: FlightDeck.working, dashed: true)
                }
                box(value.destination, color: FlightDeck.accent)
                let rect = value.destination
                if rect.width >= 12, rect.height >= 12 {
                    ForEach(0..<4, id: \.self) { i in
                        Rectangle().fill(FlightDeck.text)
                            .overlay(Rectangle().strokeBorder(FlightDeck.accent, lineWidth: 1.5))
                            .frame(width: 7, height: 7)
                            .position(x: i % 2 == 0 ? rect.minX : rect.maxX,
                                      y: i < 2 ? rect.minY : rect.maxY)
                    }
                }
                let move = value.offset == .zero ? "" : "  Δ \(value.delta) \(value.unit.rawValue)"
                Text(value.tag + move + value.sizeDescription)
                    .font(.caption.monospaced().bold())
                    .lineLimit(1)
                    .padding(5)
                    .foregroundStyle(FlightDeck.background)
                    .background(FlightDeck.accent, in: RoundedRectangle(cornerRadius: 4))
                    .fixedSize()
                    .frame(maxWidth: min(230, size.width), alignment: .leading)
                    .clipped()
                    .offset(x: max(0, min(rect.minX, size.width - 230)),
                            y: rect.minY >= 30 ? rect.minY - 30 : min(rect.maxY + 3, max(0, size.height - 25)))
            }
        }
    }

    private func box(_ rect: CGRect, color: Color, dashed: Bool = false) -> some View {
        Rectangle()
            .fill(color.opacity(dashed ? 0.08 : 0.025))
            .overlay(Rectangle().stroke(color, style: StrokeStyle(lineWidth: 1.25, dash: dashed ? [5, 4] : [])))
            .frame(width: rect.width, height: rect.height)
            .offset(x: rect.minX, y: rect.minY)
    }

    private func noteButton(for value: SurfaceSelection, in size: CGSize) -> some View {
        let rect = value.destination
        return Button { edit(value) } label: {
            Image(systemName: "plus.bubble.fill")
                .font(.system(size: 17))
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
        ForEach(Array(model.annotations.enumerated()), id: \.element.id) { index, pin in
            if pin.surfaceID == surface.surfaceID, let frame = pin.selection?.resized(to: size).destination {
                Button { model.editor = pin } label: {
                    Text("\(index + 1)").font(.caption.bold())
                        .frame(width: 24, height: 24)
                        .foregroundStyle(FlightDeck.background)
                        .background(FlightDeck.accent, in: Circle())
                        .overlay(Circle().strokeBorder(FlightDeck.text.opacity(0.65)))
                        .shadow(radius: 3)
                }
                .help(pin.note.isEmpty ? pin.context : pin.note)
                .accessibilityLabel("Edit note \(index + 1), \(pin.label)")
                .buttonStyle(.plain)
                .position(x: max(12, min(frame.maxX, size.width - 12)),
                          y: max(12, min(frame.minY >= 32 ? frame.minY - 20 : frame.minY + 16, size.height - 12)))
            }
        }
    }

}

@MainActor
struct AnnotationPalette<Surface: AnnotationSurface>: View {
    let surface: Surface
    var focusCanvas: () -> Void = {}

    var body: some View {
        HStack(spacing: 4) {
            ForEach(PickTool.allCases, id: \.self) { tool in
                Button {
                    surface.tool = tool
                    focusCanvas()
                } label: {
                    Image(systemName: tool.symbol)
                        .frame(width: 32, height: 30)
                        .foregroundStyle(surface.tool == tool ? FlightDeck.background : FlightDeck.text)
                        .background(surface.tool == tool ? FlightDeck.accent : .clear,
                                    in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
                }
                .accessibilityLabel(tool.rawValue)
                .help("\(tool.rawValue) (\(tool.shortcut))")
                .accessibilityAddTraits(surface.tool == tool ? .isSelected : [])
            }
            Divider()
            Button { surface.undo(); focusCanvas() } label: { Image(systemName: "arrow.uturn.backward").frame(width: 28) }
                .disabled(!surface.history.canUndo).help("Undo selection or move (⌘Z)")
            Button { surface.redo(); focusCanvas() } label: { Image(systemName: "arrow.uturn.forward").frame(width: 28) }
                .disabled(!surface.history.canRedo).help("Redo selection or move (⇧⌘Z)")
            Divider()
            Button { surface.picking = false } label: { Image(systemName: "xmark").frame(width: 28) }
                .help("Exit annotation mode")
        }
        .buttonStyle(.plain)
        .frame(height: 32)
        .padding(6)
        .font(.system(size: 15))
        .background(FlightDeck.field.opacity(0.97), in: RoundedRectangle(cornerRadius: FlightDeck.Radius.palette))
        .overlay(RoundedRectangle(cornerRadius: FlightDeck.Radius.palette).stroke(FlightDeck.line.opacity(0.55)))
        .shadow(color: .black.opacity(0.32), radius: 8, y: 3)
    }
}
