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
