import RexyClient
import SwiftUI

@MainActor
struct SelectionCanvas<Surface: AnnotationSurface>: View {
    @EnvironmentObject private var model: DesktopModel
    let tabID: UUID
    let surface: Surface
    @GestureState private var drag: DragGesture.Value?
    @FocusState private var focused: Bool
    @State private var cancelled = false

    var body: some View {
        GeometryReader { proxy in
            ZStack(alignment: .topLeading) {
                Color.clear
                    .contentShape(Rectangle())
                    .gesture(gesture(in: proxy.size))
                    .onContinuousHover { phase in
                        guard drag == nil else { return }
                        if case .active(let point) = phase {
                            surface.highlight(point, in: proxy.size)
                        }
                    }
                    .focusable()
                    .focused($focused)
                    .focusEffectDisabled()
                    .onKeyPress { handle($0) }
                    .accessibilityLabel("Annotation canvas")
                    .accessibilityHint("V to move, C to comment, R to mark a region, Escape to exit.")
                outlines(in: proxy.size).allowsHitTesting(false)
                if let value = preview, drag == nil {
                    noteButton(for: value, in: proxy.size)
                }
                pins(in: proxy.size)
                palette
                    .scaleEffect(min(1, proxy.size.width / 245), anchor: .bottom)
                    .padding(.bottom, 14)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
            }
            .frame(width: proxy.size.width, height: proxy.size.height, alignment: .topLeading)
            .onAppear { focused = true }
            .onChange(of: proxy.size) { surface.sizeChanged(proxy.size) }
            .onChange(of: drag == nil) { if drag == nil { cancelled = false } }
        }
    }

    private func handle(_ key: KeyPress) -> KeyPress.Result {
        guard key.modifiers.intersection([.command, .control, .option]).isEmpty else { return .ignored }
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
        case .leftArrow: surface.nudge(CGSize(width: -1, height: 0))
        case .rightArrow: surface.nudge(CGSize(width: 1, height: 0))
        case .upArrow: surface.nudge(CGSize(width: 0, height: -1))
        case .downArrow: surface.nudge(CGSize(width: 0, height: 1))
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
        if let current, !current.isRegion, current.destination.contains(drag.startLocation) {
            return current.moved(by: drag.translation)
        }
        return surface.hover?.moved(by: drag.translation)
    }

    @ViewBuilder
    private func outlines(in size: CGSize) -> some View {
        if let drag, surface.tool == .region, !cancelled {
            box(CGRect(origin: drag.startLocation, size: drag.translation).standardized,
                color: FlightDeck.working, dashed: true)
        } else {
            if drag == nil, let hover = surface.hover, hover.bounds != preview?.bounds {
                box(hover.bounds, color: FlightDeck.working.opacity(0.7))
            }
            if let value = preview {
                if value.offset != .zero {
                    box(value.bounds, color: FlightDeck.working, dashed: true)
                }
                box(value.destination, color: FlightDeck.accent)
                let rect = value.destination
                let move = value.offset == .zero ? "" : "  Δ \(value.delta) \(value.unit.rawValue)"
                Text(value.tag + move)
                    .font(.caption.monospaced().bold())
                    .padding(5)
                    .foregroundStyle(FlightDeck.background)
                    .background(FlightDeck.accent, in: RoundedRectangle(cornerRadius: 4))
                    .offset(x: max(0, min(rect.minX, size.width - 170)),
                            y: max(0, rect.minY - 23))
            }
        }
    }

    private func box(_ rect: CGRect, color: Color, dashed: Bool = false) -> some View {
        Rectangle()
            .fill(color.opacity(0.12))
            .overlay(Rectangle().stroke(color, style: StrokeStyle(lineWidth: 2, dash: dashed ? [5, 4] : [])))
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
                  y: max(16, min(rect.maxY, size.height - 16)))
    }

    private func pins(in size: CGSize) -> some View {
        ForEach(Array(model.annotations.enumerated()), id: \.element.id) { index, pin in
            if pin.surfaceID == surface.surfaceID, let frame = pin.selection?.resized(to: size).destination {
                Button { model.editor = pin } label: {
                    Text("\(index + 1)").font(.caption.bold())
                        .frame(width: 24, height: 24)
                        .foregroundStyle(FlightDeck.background)
                        .background(FlightDeck.accent, in: Circle())
                        .shadow(radius: 3)
                }
                .help(pin.note.isEmpty ? pin.context : pin.note)
                .buttonStyle(.plain)
                .position(x: max(12, min(frame.maxX, size.width - 12)),
                          y: max(12, min(frame.minY, size.height - 12)))
            }
        }
    }

    private var palette: some View {
        HStack(spacing: 4) {
            ForEach(PickTool.allCases, id: \.self) { tool in
                Button {
                    surface.tool = tool
                    focused = true
                } label: {
                    Image(systemName: tool.symbol)
                        .frame(width: 32, height: 30)
                        .foregroundStyle(surface.tool == tool ? FlightDeck.background : FlightDeck.text)
                        .background(surface.tool == tool ? FlightDeck.accent : .clear,
                                    in: RoundedRectangle(cornerRadius: 6))
                }
                .accessibilityLabel(tool.rawValue)
                .help(tool.rawValue)
            }
            Divider()
            Button { surface.undo() } label: { Image(systemName: "arrow.uturn.backward").frame(width: 28) }
                .disabled(!surface.history.canUndo).help("Undo selection or move")
            Button { surface.redo() } label: { Image(systemName: "arrow.uturn.forward").frame(width: 28) }
                .disabled(!surface.history.canRedo).help("Redo selection or move")
            Divider()
            Button { surface.picking = false } label: { Image(systemName: "xmark").frame(width: 28) }
                .help("Exit annotation mode")
        }
        .buttonStyle(.plain)
        .frame(height: 32)
        .padding(6)
        .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).stroke(FlightDeck.line.opacity(0.55)))
        .shadow(color: .black.opacity(0.32), radius: 8, y: 3)
    }
}
