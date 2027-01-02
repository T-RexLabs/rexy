import SwiftUI

/// The expanded surface owns zoom, never the chat scroll view.
struct PreviewCanvas: View {
    let image: NSImage
    let description: String
    var selection: Binding<CGRect?>?
    @State private var step = 0
    @GestureState private var pinch: CGFloat = 1

    var body: some View {
        let scale = min(8, max(1, pow(2.0, Double(step) / 2) * pinch))
        GeometryReader { area in
            let fit = min(area.size.width / max(1, image.size.width),
                          area.size.height / max(1, image.size.height))
            ScrollView([.horizontal, .vertical]) {
                Image(nsImage: image).resizable()
                    .frame(width: image.size.width * fit * scale, height: image.size.height * fit * scale)
                    .overlay {
                        if let selection { RegionOverlay(selection: selection) }
                    }
                    .frame(minWidth: area.size.width, minHeight: area.size.height)
                    .accessibilityLabel(Text(verbatim: description))
            }
            .scrollBounceBehavior(.basedOnSize)
        }
        .background(FlightDeck.field)
        .simultaneousGesture(MagnifyGesture()
            .updating($pinch) { value, state, _ in state = value.magnification }
            .onEnded { value in
                let delta = 2 * log2(max(0.125, value.magnification))
                step = min(6, max(0, step + Int(delta.rounded())))
            })
        HStack(spacing: 8) {
            Button { step -= 1 } label: { Image(systemName: "minus") }
                .iconControl("Zoom out").disabled(step == 0)
                .keyboardShortcut("-", modifiers: .command)
            Text("\(Int((scale * 100).rounded()))%")
                .monospacedDigit().frame(minWidth: 48)
                .accessibilityLabel("Zoom relative to fit")
                .accessibilityValue("\(Int((scale * 100).rounded()))%")
            Button { step += 1 } label: { Image(systemName: "plus") }
                .iconControl("Zoom in").disabled(step >= 6)
                .keyboardShortcut("+", modifiers: .command)
            Button("Fit") { step = 0 }
                .buttonStyle(ControlStyle()).disabled(step == 0)
                .keyboardShortcut("0", modifiers: .command)
                .help("Fit to window")
        }
        .font(FlightDeck.TypeScale.secondary)
    }
}

struct PreviewSheet<Actions: View, Content: View>: View {
    @Environment(\.dismiss) private var dismiss
    let title: String
    @ViewBuilder let actions: Actions
    @ViewBuilder let content: Content

    var body: some View {
        VStack(spacing: 12) {
            HStack(spacing: 12) {
                Text(verbatim: title).font(FlightDeck.TypeScale.heading)
                    .lineLimit(1).truncationMode(.middle).help(title)
                Spacer(minLength: 0)
                actions
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }
            content
        }
        .foregroundStyle(FlightDeck.text)
        .padding(16).frame(width: 780, height: 560).background(FlightDeck.background)
    }
}

struct PreviewPhoto: View {
    let image: NSImage
    let title: String
    @State private var enlarged = false

    var body: some View {
        Button { enlarged = true } label: {
            Image(nsImage: image).resizable().scaledToFit()
                .frame(maxWidth: image.size.width, maxHeight: min(320, image.size.height))
                .clipShape(RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
                .overlay(alignment: .bottomTrailing) {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                        .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.text)
                        .padding(7).background(FlightDeck.background.opacity(0.85), in: Circle()).padding(6)
                }
        }
        .buttonStyle(.plain).accessibilityLabel("Enlarge image").accessibilityHint(title).help("Enlarge image")
        .sheet(isPresented: $enlarged) {
            PreviewSheet(title: title.isEmpty ? "Image" : title) { EmptyView() } content: {
                if let bitmap = image.cgImage(forProposedRect: nil, context: nil, hints: nil) {
                    PictureInspection(image: bitmap, title: title.isEmpty ? "Image" : title)
                }
            }
        }
    }
}
