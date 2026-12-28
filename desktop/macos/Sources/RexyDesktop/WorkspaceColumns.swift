import SwiftUI

/// Keep the preview at half the window until the user moves a divider.
/// Only the preferred widths persist when a narrow window constrains a pane.
struct WorkspaceColumns {
    let sidebar: CGFloat
    let chat: CGFloat

    init(width: CGFloat, showsSidebar: Bool, split: Bool,
         sidebarWidth: CGFloat?, chatWidth: CGFloat?) {
        let sidebarMax = max(184, min(320, width - (split ? 737 : 321)))
        sidebar = showsSidebar ? min(max(sidebarWidth ?? (width * 0.18).rounded(), 184), sidebarMax) : 0
        let available = max(split ? 736 : 320, width - sidebar - (showsSidebar ? 1 : 0))
        let preferred = chatWidth ?? (width * 0.32).rounded()
        chat = split ? min(max(preferred, 320), available - 416) : available
    }
}

struct WorkspaceDivider: View {
    let name: String
    let width: CGFloat
    @Binding var preference: CGFloat?
    @State private var initial: CGFloat?
    @State private var hovering = false

    var body: some View {
        Rectangle()
            .fill(hovering || initial != nil ? FlightDeck.line : FlightDeck.line.opacity(0.25))
            .frame(width: 1)
            .overlay {
                Color.clear.frame(width: 7).contentShape(Rectangle())
                    .background(ResizeCursor())
                    .onHover { hovering = $0 }
                    .onTapGesture(count: 2) { preference = nil }
                    .gesture(DragGesture(minimumDistance: 1, coordinateSpace: .global)
                        .onChanged { value in
                            if initial == nil { initial = width }
                            preference = (initial ?? width) + value.translation.width
                        }
                        .onEnded { _ in
                            preference = width
                            initial = nil
                        })
            }
            .zIndex(1)
            .accessibilityElement()
            .accessibilityLabel(name)
            .accessibilityValue("\(Int(width)) points")
            .accessibilityAdjustableAction { direction in
                preference = width + (direction == .increment ? 20 : -20)
            }
            .accessibilityAction(named: "Reset width") { preference = nil }
    }
}

private struct ResizeCursor: NSViewRepresentable {
    final class Handle: NSView {
        override func resetCursorRects() { addCursorRect(bounds, cursor: .resizeLeftRight) }
    }
    func makeNSView(context: Context) -> NSView { Handle(frame: .zero) }
    func updateNSView(_ nsView: NSView, context: Context) {}
}
