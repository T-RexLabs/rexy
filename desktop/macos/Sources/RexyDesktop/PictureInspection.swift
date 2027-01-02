import SwiftUI

struct PictureInspection: View {
    @Environment(\.previewOrigin) private var origin
    @Environment(\.dismiss) private var dismiss
    let image: CGImage
    let title: String
    @State private var selecting = false
    @State private var region: CGRect?
    @State private var note = ""

    var body: some View {
        PreviewCanvas(image: NSImage(cgImage: image, size: .zero), description: title,
                      selection: selecting ? $region : nil)
        if origin != nil {
            Hairline()
            HStack(spacing: 10) {
                Button {
                    selecting.toggle()
                    region = nil
                } label: {
                    Label(selecting ? "Clear selection" : "Select area", systemImage: selecting ? "xmark" : "crop")
                }
                .buttonStyle(ControlStyle()).fixedSize()
                if selecting && region == nil {
                    Text("Drag over the part you want to use.").foregroundStyle(FlightDeck.muted)
                    Spacer()
                } else {
                    TextField("Add a note…", text: $note)
                        .accessibilityLabel("Image note").textFieldStyle(.roundedBorder)
                    Text(selecting ? "Area only" : "Whole image")
                        .foregroundStyle(FlightDeck.muted).fixedSize()
                }
                PreviewActions(name: title + (selecting ? " · Detail" : ""),
                               selection: .picture(image, region, note), added: { dismiss() })
                    .disabled(selecting && region == nil)
            }
            .font(FlightDeck.TypeScale.interface)
            .frame(height: 32)
        }
    }
}

/// Attached to the fitted image, excluding letterboxing. Unit coordinates
/// survive zoom changes and do not depend on the display's backing scale.
struct RegionOverlay: View {
    @Binding var selection: CGRect?

    var body: some View {
        GeometryReader { area in
            let size = area.size
            Color.clear.contentShape(Rectangle())
                .gesture(DragGesture(minimumDistance: 1).onChanged { drag in
                    let raw = CGRect(origin: drag.startLocation, size: drag.translation).standardized
                    let rect = raw.intersection(CGRect(origin: .zero, size: size))
                    guard rect.width >= 3, rect.height >= 3 else { selection = nil; return }
                    selection = rect.applying(.init(scaleX: 1 / size.width, y: 1 / size.height))
                })
            if let selection {
                let box = selection.applying(.init(scaleX: size.width, y: size.height))
                Path { path in
                    path.addRect(CGRect(origin: .zero, size: size))
                    path.addRect(box)
                }
                .fill(FlightDeck.background.opacity(0.55), style: FillStyle(eoFill: true))
                .allowsHitTesting(false)
                Rectangle().strokeBorder(FlightDeck.accent, lineWidth: 2)
                    .frame(width: box.width, height: box.height)
                    .position(x: box.midX, y: box.midY)
                    .allowsHitTesting(false)
            }
        }
    }
}
