import SwiftUI

/// The Dock icon and the small transcript avatar use the same 24 × 20 grid.
struct RexyMark: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        let outline = [(9,0),(21,0),(21,2),(24,2),(24,10),(21,10),(21,8),
                       (19,8),(19,10),(16,10),(16,8),(14,8),(14,12),(22,12),
                       (22,14),(11,14),(11,17),(7,17),(7,20),(3,20),(3,17),
                       (1,17),(1,7),(4,7),(4,4),(9,4)]
        path.addLines(outline.map { CGPoint(x: $0.0, y: $0.1) })
        path.closeSubpath()
        path.addRect(CGRect(x: 12, y: 3, width: 3, height: 3))
        path.addRect(CGRect(x: 20, y: 4, width: 2, height: 2))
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
            RexyAvatar(scale: large ? 1.5 : 0.9)
            Text(large ? "Rexy Desktop" : "Rexy")
                .font(large ? FlightDeck.TypeScale.brand : FlightDeck.TypeScale.heading)
                .tracking(large ? -0.65 : -0.2)
        }
        .accessibilityElement(children: .combine)
    }
}
