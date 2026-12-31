import SwiftUI

/// The label owns the target. Padding outside a plain button leaves dead space.
struct ControlStyle: ButtonStyle {
    enum Size {
        case regular, compact
        var side: CGFloat { self == .regular ? FlightDeck.Control.regular : FlightDeck.Control.compact }
    }

    var size: Size = .regular

    func makeBody(configuration: Configuration) -> some View {
        Target(configuration: configuration, side: size.side)
    }

    private struct Target: View {
        @Environment(\.isEnabled) private var enabled
        @State private var hovered = false
        let configuration: Configuration
        let side: CGFloat

        var body: some View {
            configuration.label
                .frame(minWidth: side, minHeight: side)
                .contentShape(Rectangle())
                .background {
                    if enabled && (hovered || configuration.isPressed) {
                        RoundedRectangle(cornerRadius: FlightDeck.Radius.compact)
                            .fill(FlightDeck.line.opacity(configuration.isPressed ? 0.4 : 0.19))
                    }
                }
                .opacity(enabled ? 1 : 0.42)
                .onHover { hovered = $0 }
        }
    }
}

extension View {
    func iconControl(_ name: String, size: ControlStyle.Size = .regular) -> some View {
        buttonStyle(ControlStyle(size: size))
            .accessibilityLabel(Text(verbatim: name))
            .help(Text(verbatim: name))
    }
}

/// Short guidance for a pane or search result with no content. Keep actions
/// outside the message so they remain separate keyboard targets.
struct EmptyPane: View {
    let title: String
    let icon: String
    var detail: String? = nil

    var body: some View {
        VStack(spacing: FlightDeck.Spacing.small) {
            Image(systemName: icon).font(FlightDeck.TypeScale.title).accessibilityHidden(true)
            Text(title).font(FlightDeck.TypeScale.heading).foregroundStyle(FlightDeck.text)
            if let detail { Text(detail).font(FlightDeck.TypeScale.secondary) }
        }
        .foregroundStyle(FlightDeck.muted)
        .multilineTextAlignment(.center)
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: 310)
        .padding(FlightDeck.Spacing.panel)
    }
}

/// Keep child actions outside the toggle. The native representation retains
/// the disclosure triangle role and its expanded state for assistive tools.
struct SectionDisclosureStyle: DisclosureGroupStyle {
    func makeBody(configuration: Configuration) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Button { configuration.isExpanded.toggle() } label: {
                HStack(spacing: FlightDeck.Spacing.compact) {
                    Image(systemName: configuration.isExpanded ? "chevron.down" : "chevron.right")
                        .font(FlightDeck.TypeScale.caption.weight(.semibold))
                        .frame(width: 14)
                        .accessibilityHidden(true)
                    configuration.label.multilineTextAlignment(.leading)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, FlightDeck.Spacing.tight)
                .padding(.vertical, FlightDeck.Spacing.tight)
            }
            .buttonStyle(ControlStyle())
            .focusable()
            .onKeyPress(keys: [.space, .return, .leftArrow, .rightArrow]) { press in
                guard press.modifiers.intersection([.command, .control, .option, .shift]).isEmpty else {
                    return .ignored
                }
                switch press.key {
                case .leftArrow: configuration.isExpanded = false
                case .rightArrow: configuration.isExpanded = true
                default: configuration.isExpanded.toggle()
                }
                return .handled
            }
            .accessibilityRepresentation {
                DisclosureGroup(isExpanded: configuration.$isExpanded) {
                    EmptyView()
                } label: { configuration.label }
                .disclosureGroupStyle(.automatic)
            }
            if configuration.isExpanded {
                configuration.content
            }
        }
    }
}
