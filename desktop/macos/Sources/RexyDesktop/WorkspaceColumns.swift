import SwiftUI

/// Keep the preview at half the window until the user moves a divider.
/// Only the preferred widths persist when a narrow window constrains a pane.
struct WorkspaceColumns {
    let sidebar: CGFloat
    let chat: CGFloat
    let sidebarRange: ClosedRange<CGFloat>
    let chatRange: ClosedRange<CGFloat>

    init(width: CGFloat, showsSidebar: Bool, split: Bool,
         sidebarWidth: CGFloat?, chatWidth: CGFloat?) {
        sidebarRange = 184...max(184, min(320, width - (split ? 737 : 321)))
        sidebar = showsSidebar ? sidebarRange.clamp(sidebarWidth ?? (width * 0.18).rounded()) : 0
        let available = max(split ? 736 : 320, width - sidebar - (showsSidebar ? 1 : 0))
        let preferred = chatWidth ?? (width * 0.32).rounded()
        chatRange = 320...max(320, available - 416)
        chat = split ? chatRange.clamp(preferred) : available
    }
}

private extension ClosedRange where Bound == CGFloat {
    func clamp(_ value: CGFloat) -> CGFloat { Swift.min(Swift.max(value, lowerBound), upperBound) }
}

struct WorkspaceDivider: View {
    let name: String
    let width: CGFloat
    let range: ClosedRange<CGFloat>
    @Binding var preference: CGFloat?
    @State private var dragging = false
    @State private var hovering = false

    var body: some View {
        ResizeHandle(width: width, dragging: $dragging) { value in
            preference = value.map(range.clamp)
        }
            .frame(width: 9)
            .background {
                Rectangle()
                    .fill(hovering || dragging ? FlightDeck.line : FlightDeck.line.opacity(0.25))
                    .frame(width: 1)
            }
            .onHover { hovering = $0 }
            .padding(.horizontal, -4)
            .zIndex(1)
            .accessibilityElement()
            .accessibilityLabel(name)
            .accessibilityValue("\(Int(width)) points")
            .accessibilityAdjustableAction { direction in
                preference = range.clamp(width + (direction == .increment ? 20 : -20))
            }
            .accessibilityAction(named: "Reset width") { preference = nil }
    }
}

// Measure in window coordinates because the divider moves during the drag.
// Always apply the release position, even when SwiftUI has not laid out the
// preceding mouseDragged update yet.
private struct ResizeHandle: NSViewRepresentable {
    let width: CGFloat
    @Binding var dragging: Bool
    let resize: (CGFloat?) -> Void

    final class Handle: NSView {
        var config: ResizeHandle?
        private var origin: CGFloat?
        override var mouseDownCanMoveWindow: Bool { false }
        override func resetCursorRects() { addCursorRect(bounds, cursor: .resizeLeftRight) }

        override func mouseDown(with event: NSEvent) {
            guard let config else { return }
            if event.clickCount == 2 {
                config.resize(nil)
                return
            }
            origin = event.locationInWindow.x - config.width
        }

        override func mouseDragged(with event: NSEvent) {
            guard let origin else { return }
            config?.dragging = true
            config?.resize(event.locationInWindow.x - origin)
        }

        override func mouseUp(with event: NSEvent) {
            if let origin, config?.dragging == true {
                config?.resize(event.locationInWindow.x - origin)
            }
            config?.dragging = false
            origin = nil
        }
    }

    func makeNSView(context: Context) -> Handle { Handle(frame: .zero) }
    func updateNSView(_ view: Handle, context: Context) { view.config = self }
}
