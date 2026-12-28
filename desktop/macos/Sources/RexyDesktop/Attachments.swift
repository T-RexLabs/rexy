import AppKit
import RexyClient
import SwiftUI
import UniformTypeIdentifiers

extension DesktopModel {
    func pickAttachments() {
        let panel = NSOpenPanel()
        panel.directoryURL = root
        panel.allowsMultipleSelection = true
        if panel.runModal() == .OK { _ = attachFiles(panel.urls) }
    }

    func attachFiles(_ urls: [URL]) -> Bool {
        guard !busy, let root else { return false }
        let base = root.resolvingSymlinksInPath().standardizedFileURL
        for url in urls where url.isFileURL {
            let resolved = url.resolvingSymlinksInPath().standardizedFileURL
            let path = resolved.pathComponents.dropFirst(base.pathComponents.count).joined(separator: "/")
            guard resolved.pathComponents.starts(with: base.pathComponents),
                  WorkspaceReference.file(path, root: base) != nil else {
                error = "Choose a regular file inside this project."
                return false
            }
            tabs.show(.files(resolved))
            attach(Annotation(tabID: tabs.active.id, file: resolved, path: path))
        }
        return urls.contains(where: \.isFileURL)
    }

    func pasteImage() {
        guard !offline && provider != .anthropic else {
            error = "Connect an image-capable ChatGPT or OpenAI model to paste a screenshot."
            return
        }
        guard !busy, let image = NSImage(pasteboard: .general),
              let data = image.tiffRepresentation, let rep = NSBitmapImageRep(data: data),
              let png = rep.representation(using: .png, properties: [:]) else {
            error = "Copy an image or screenshot to the clipboard first."
            return
        }
        let images = annotations.compactMap(\.image)
        guard png.count <= 2_949_000, images.count < 8,
              images.reduce(0, { $0 + $1.utf8.count }) + 22 + 4 * ((png.count + 2) / 3) <= 3_932_160 else {
            error = "This image exceeds the message limit. Crop it or remove another image."
            return
        }
        attach(Annotation(tabID: tabs.active.id, image: "data:image/png;base64," + png.base64EncodedString(),
                          label: "Image · \(rep.pixelsWide) × \(rep.pixelsHigh)"))
    }

    func reveal(_ pin: Annotation) {
        if pin.image != nil { editor = pin; return }
        revealWorkspace()
        if let file = pin.file {
            tabs.show(.files(file))
            focusLines = pin.lines
            lineRequest = UUID()
            return
        }
        guard let tab = tabs.items.first(where: { $0.id == pin.tabID }) else { editor = pin; return }
        tabs.select(tab)
        guard let selection = pin.selection else { editor = pin; return }
        switch tab.content {
        case .browser(let browser) where browser.surfaceID == pin.surfaceID && browser.picking:
            browser.history.record(selection)
        case .app where tabs.appWindow.surfaceID == pin.surfaceID && tabs.appWindow.frozen:
            tabs.appWindow.annotate()
            tabs.appWindow.history.record(selection)
        default:
            editor = pin
        }
    }
}

struct AttachmentStrip: View {
    @EnvironmentObject private var model: DesktopModel

    var body: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 6) {
                ForEach(model.annotations) { pin in
                    HStack {
                        Button { model.reveal(pin) } label: {
                            Label(pin.label, systemImage: pin.image != nil ? "photo" : pin.file != nil ? "doc" : "viewfinder")
                                .lineLimit(1).truncationMode(.middle).frame(maxWidth: 200)
                        }
                        .help(pin.text)
                        Button { model.editor = pin } label: { Image(systemName: "pencil") }
                            .accessibilityLabel("Edit annotation")
                        Button { model.remove(pin) } label: { Image(systemName: "xmark") }
                            .accessibilityLabel("Remove attachment")
                    }
                    .padding(.horizontal, 8).padding(.vertical, 6)
                    .foregroundStyle(FlightDeck.accent)
                    .background(FlightDeck.accent.opacity(0.08), in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
                    .overlay(RoundedRectangle(cornerRadius: FlightDeck.Radius.compact)
                        .strokeBorder(FlightDeck.accent.opacity(0.4)).allowsHitTesting(false))
                }
            }
        }
        .scrollIndicators(.hidden)
        .fixedSize(horizontal: false, vertical: true)
    }
}
