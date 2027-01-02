import SwiftUI

/// Keep the same targets on both sides of the transition into the editor.
struct PageToolbar<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        HStack(spacing: FlightDeck.Spacing.tight) {
            content()
        }
        .font(FlightDeck.TypeScale.secondary.weight(.medium))
        .foregroundStyle(FlightDeck.text)
        .buttonStyle(ControlStyle())
        .menuStyle(.button)
        .menuIndicator(.hidden)
        .padding(3)
        .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
        .overlay {
            RoundedRectangle(cornerRadius: FlightDeck.Radius.row)
                .strokeBorder(FlightDeck.rule)
                .allowsHitTesting(false)
        }
    }
}

struct PageTool: View {
    let title: String
    let icon: String
    var compact = false
    var active = false
    var menu = false

    init(_ title: String, _ icon: String, compact: Bool = false, active: Bool = false, menu: Bool = false) {
        self.title = title
        self.icon = icon
        self.compact = compact
        self.active = active
        self.menu = menu
    }

    var body: some View {
        HStack(spacing: FlightDeck.Spacing.compact) {
            Image(systemName: icon)
                .font(FlightDeck.TypeScale.interface)
            if !compact { Text(verbatim: title) }
            if menu { Image(systemName: "chevron.down").imageScale(.small) }
        }
        .padding(.horizontal, compact ? 0 : FlightDeck.Spacing.small)
        .frame(minWidth: FlightDeck.Control.regular, minHeight: FlightDeck.Control.regular)
        .foregroundStyle(active ? FlightDeck.accent : FlightDeck.text)
        .background(active ? FlightDeck.accent.opacity(0.13) : Color.clear,
                    in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
        .fixedSize()
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: title))
    }
}
