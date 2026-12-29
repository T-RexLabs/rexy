import SwiftUI

/// The Dock icon and the small transcript avatar use the same 24 × 20 grid.
struct RexyMark: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        let outline = [(8,0),(21,0),(21,2),(24,2),(24,11),(21,11),(21,9),
                       (19,9),(19,11),(16,11),(16,9),(13,9),(13,12),(22,12),
                       (22,14),(11,14),(11,17),(7,17),(7,20),(2,20),(2,17),
                       (0,17),(0,7),(3,7),(3,4),(8,4)]
        path.addLines(outline.map { CGPoint(x: $0.0, y: $0.1) })
        path.closeSubpath()
        path.addRect(CGRect(x: 11, y: 3, width: 3, height: 3))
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
        HStack(spacing: large ? 12 : 8) {
            RexyAvatar(scale: large ? 1.5 : 1)
            Text(large ? "Rexy Desktop" : "Rexy")
                .font(large ? FlightDeck.TypeScale.brand : FlightDeck.TypeScale.heading)
                .tracking(large ? -0.65 : -0.2)
        }
        .accessibilityElement(children: .combine)
    }
}

/// A static working indicator keeps the logo still during long streamed responses.
struct RexyWorkingMark: View {
    var body: some View {
        RexyAvatar()
            .overlay(alignment: .bottomTrailing) {
                Circle().fill(FlightDeck.working).frame(width: 7, height: 7)
                    .background(Circle().fill(FlightDeck.background).padding(-2))
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("Rexy is responding")
    }
}
