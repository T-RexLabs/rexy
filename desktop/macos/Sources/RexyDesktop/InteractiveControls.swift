import SwiftUI

/// The label owns the target. Padding outside a plain button leaves dead space.
struct ControlStyle: ButtonStyle {
    enum Size {
        case regular, compact
        var side: CGFloat { self == .regular ? 28 : 24 }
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

/// Keep child actions outside the toggle. The native representation retains
/// the disclosure triangle role and its expanded state for assistive tools.
struct SectionDisclosureStyle: DisclosureGroupStyle {
    func makeBody(configuration: Configuration) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Button { configuration.isExpanded.toggle() } label: {
                HStack(spacing: 6) {
                    Image(systemName: configuration.isExpanded ? "chevron.down" : "chevron.right")
                        .font(FlightDeck.TypeScale.caption.weight(.semibold))
                        .frame(width: 14)
                        .accessibilityHidden(true)
                    configuration.label.multilineTextAlignment(.leading)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 3)
                .padding(.vertical, 4)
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
