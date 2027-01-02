import SwiftUI

/// The Dock icon and the small transcript avatar use the same 24 × 20 grid.
struct RexyMark: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        // A whole T. rex with a raised tail, a small forearm and two feet.
        // Leave at least one full point of air between the jaw and snout.
        let outline = [(13,0),(21,0),(21,1),(24,1),(24,6),(17,6),(17,7),
                       (22,7),(22,9),(16,9),(16,10),(19,10),(19,13),
                       (17,13),(17,12),(16,12),(16,15),(14,15),(14,18),
                       (16,18),(16,20),(12,20),(12,16),(10,16),(10,17),
                       (8,17),(8,18),(10,18),(10,20),(6,20),(6,16),
                       (4,16),(4,15),(2,15),(2,13),(0,13),(0,6),(2,6),
                       (2,9),(4,9),(4,11),(7,11),(7,9),(9,9),(9,7),
                       (11,7),(11,2),(13,2)]
        path.addLines(outline.map { CGPoint(x: $0.0, y: $0.1) })
        path.closeSubpath()
        path.addRect(CGRect(x: 14, y: 2, width: 2, height: 2))
        path.addRect(CGRect(x: 21, y: 3, width: 1, height: 1))
        return path.applying(CGAffineTransform(a: rect.width / 24, b: 0, c: 0,
                                               d: rect.height / 20, tx: rect.minX, ty: rect.minY))
    }
}

struct RexyAvatar: View {
    var scale: CGFloat = 1

    var body: some View {
        RexyMark().fill(FlightDeck.accent, style: FillStyle(eoFill: true, antialiased: false))
            .frame(width: 24 * scale, height: 20 * scale)
            .accessibilityHidden(true)
    }
}

struct RexyWordmark: View {
    var large = false
    var body: some View {
        HStack(spacing: large ? 12 : 7) {
            RexyAvatar(scale: large ? 1.5 : 1)
            Text(large ? "Rexy Desktop" : "Rexy")
                .font(large ? FlightDeck.TypeScale.brand : FlightDeck.TypeScale.heading)
                .tracking(large ? -0.65 : -0.2)
        }
        .accessibilityElement(children: .combine)
    }
}
