import SwiftUI

enum FlightDeck {
    static let background = color(0x0F1417)
    static let panel = color(0x21292D)
    static let field = color(0x171D20)
    static let selection = color(0x414D51)
    static let composer = color(0x303B40)
    static let text = color(0xF2EDE1)
    static let muted = color(0xB4BDBE)
    static let line = color(0x75868B)
    static let accent = color(0xFF9253)
    static let working = color(0x88DDE1)
    static let success = color(0x9AD6AE)
    static let warning = color(0xFFD275)
    static let error = color(0xFF8681)
    static let emphasis = color(0xE5CBB3)
    static let inlineCode = color(0xBADFE1)
    static let addedBackground = color(0x172F29)
    static let removedBackground = color(0x392326)

    private static func color(_ rgb: Int) -> Color {
        Color(.sRGB, red: Double(rgb >> 16) / 255,
              green: Double((rgb >> 8) & 255) / 255,
              blue: Double(rgb & 255) / 255)
    }
}

extension FlightDeck {
    enum TypeScale {
        // Keep controls independent of the conversation size, including those
        // embedded in a transcript (review cards, actions and disclosures).
        static let title = Font.system(size: 15, weight: .semibold)
        static let heading = Font.system(size: 14, weight: .semibold)
        static let interface = Font.body
        static let label = Font.headline
        static let secondary = Font.callout
        static let caption = Font.system(size: 11)
        static let code = Font.system(size: 12, design: .monospaced)
        static let icon = Font.system(size: 14)
        static let brand = Font.system(size: 22, weight: .semibold)

        struct Conversation {
            static let defaultSize = 14.0
            static let range = 12.0...22.0
            let size: Double

            var body: Font { .system(size: size) }
            var input: Font { .system(size: max(Self.range.lowerBound, size - 1)) }
            var code: Font { .system(size: max(12, size - 2), design: .monospaced) }
            var lineSpacing: CGFloat { (size / 5).rounded() }

            func heading(level: Int) -> Font {
                .system(size: size + (level == 1 ? 4 : level == 2 ? 3 : 1), weight: .semibold)
            }
        }
    }

    enum Radius {
        static let compact: CGFloat = 5
        static let row: CGFloat = 7
        static let palette: CGFloat = 13
        static let composer: CGFloat = 17
    }

    enum Spacing {
        static let tight: CGFloat = 4
        static let small: CGFloat = 8
        static let section: CGFloat = 24
        static let major: CGFloat = 32
        static let compact: CGFloat = 6
        static let row: CGFloat = 12
        static let panel: CGFloat = 16
        static let transcript: CGFloat = 20
        static let header: CGFloat = 52
        static let toolbar: CGFloat = 48
        static let search: CGFloat = 42
        static let sidebarInset: CGFloat = 10
        static let footer: CGFloat = 41
    }

    enum Control {
        static let compact: CGFloat = 24
        static let regular: CGFloat = 28
        static let row: CGFloat = 32
        // Center the panel toggle one control width from the pane edge.
        static let panelInset = regular / 2
    }

    static let rule = line.opacity(0.24)
    static let active = selection.opacity(0.55)
}

struct Hairline: View {
    @Environment(\.displayScale) private var scale
    var body: some View {
        FlightDeck.rule.frame(height: 1 / scale).accessibilityHidden(true)
    }
}
