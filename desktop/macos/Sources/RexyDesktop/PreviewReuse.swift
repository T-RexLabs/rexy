import CryptoKit
import RexyClient
import SwiftUI
import UniformTypeIdentifiers

struct PreviewOrigin {
    let source: LibraryOrigin
    let anchor: ReplyAnchor
}

private struct OriginKey: EnvironmentKey {
    static let defaultValue: PreviewOrigin? = nil
}

extension EnvironmentValues {
    var previewOrigin: PreviewOrigin? {
        get { self[OriginKey.self] }
        set { self[OriginKey.self] = newValue }
    }
}

/// A snapshot contains only the material shown in the viewer. It cannot
/// resolve a URL, open a file, or add a new project grant.
struct PreviewCopy: Identifiable, Sendable {
    let item: LibraryItem
    let image: String?
    var id: String { item.id }

    init(origin: PreviewOrigin, name: String, kind: LibraryItem.Kind, text: String,
         image: String? = nil, diagramIndex: Int? = nil) {
        // Original linked diagrams keep their ordinal. Independent selections
        // use a separate range so repeated saves cannot replace other excerpts.
        let part: Int
        if let diagramIndex {
            part = diagramIndex
        } else {
            var hash = SHA256()
            for field in [String(origin.anchor.block), name, text, image ?? ""] {
                hash.update(data: Data("\(field.utf8.count):".utf8))
                hash.update(data: Data(field.utf8))
            }
            part = -1 - hash.finalize().prefix(7).reduce(0) { ($0 << 8) | Int($1) }
        }
        item = origin.source.item(origin.anchor.message, kind, name, text, part: part)
        self.image = image
    }

    func attachment() throws -> FileSnapshot {
        let file = try item.snapshot(image: image)
        guard file.options.count <= 1 else {
            throw ClientError("Select a shorter passage or save this copy to Library.")
        }
        return file
    }
}

enum PreviewSelection {
    case picture(CGImage, CGRect?, String)
    case passage(String)
    case diagram(String, Int?)

    func prepare(origin: PreviewOrigin, name: String) throws -> PreviewCopy {
        switch self {
        case .passage(let text):
            guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  text.utf8.count <= FileSnapshot.textLimit else { throw ClientError("Select a shorter passage.") }
            return PreviewCopy(origin: origin, name: name, kind: .document, text: text)
        case .diagram(let text, let index):
            return PreviewCopy(origin: origin, name: name, kind: .diagram, text: text, diagramIndex: index)
        case .picture(let image, let region, let note):
            guard note.utf8.count <= 2048 else { throw ClientError("Shorten your image note.") }
            let pixels = try Self.crop(image, region: region)
            let data = NSMutableData()
            guard let destination = CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil) else {
                throw ClientError("Cannot create the image.")
            }
            CGImageDestinationAddImage(destination, pixels, nil)
            guard CGImageDestinationFinalize(destination) else { throw ClientError("Cannot encode this image.") }
            let url = try FileSnapshot.previewPNG(data as Data, pixels: pixels, name: name)
            return PreviewCopy(origin: origin, name: name, kind: .image, text: note, image: url)
        }
    }

    static func crop(_ image: CGImage, region: CGRect?) throws -> CGImage {
        guard let region else { return image }
        let bounds = CGRect(x: 0, y: 0, width: image.width, height: image.height)
        let rect = region.standardized.applying(.init(scaleX: bounds.width, y: bounds.height))
            .intersection(bounds).integral
        guard rect.width >= 2, rect.height >= 2, let result = image.cropping(to: rect) else {
            throw ClientError("Draw a larger selection.")
        }
        return result
    }
}

struct PreviewActions: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.previewOrigin) private var origin
    let name: String
    let selection: PreviewSelection
    var compact = false
    var added: () -> Void = {}
    @State private var saving: PreviewCopy?
    @State private var working = false
    @State private var failure: String?
    @State private var saved = false
    @State private var preparation: Task<Void, Never>?

    var body: some View {
        if let origin {
            Group {
                if compact {
                    Menu {
                        Button("Add source to message") { prepare(origin, save: false) }
                        Button("Save diagram to Library…") { prepare(origin, save: true) }
                    } label: { Image(systemName: "ellipsis").frame(width: 24, height: 24) }
                        .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                        .accessibilityLabel("Diagram actions").help("Diagram actions")
                } else {
                    HStack(spacing: 8) {
                        Button { prepare(origin, save: true) } label: { Image(systemName: saved ? "checkmark" : "bookmark") }
                            .iconControl(saved ? "Saved to Library" : "Save to Library")
                        Button("Add to message") { prepare(origin, save: false) }
                            .buttonStyle(ControlStyle()).fixedSize()
                    }
                }
            }
            .disabled(working)
            .sheet(item: $saving) { copy in
                SaveLibraryItem(item: copy.item, image: copy.image, fromReply: true, showSelection: true) { _ in
                    saved = true
                    DesktopTelemetry.interaction(.contextSave)
                }
                .environmentObject(model)
            }
            .alert("Cannot reuse selection", isPresented: Binding(get: { failure != nil }, set: { if !$0 { failure = nil } })) {
                Button("OK") { failure = nil }
            } message: { Text(verbatim: failure ?? "") }
            .onDisappear { preparation?.cancel() }
            .task(id: saved) {
                guard saved else { return }
                try? await Task.sleep(for: .seconds(2))
                saved = false
            }
        }
    }

    private func prepare(_ origin: PreviewOrigin, save: Bool) {
        let chat = origin.source.chat
        let span = DesktopTelemetry.begin(.selectionPrepare)
        working = true
        preparation = Task {
            defer {
                working = false
                preparation = nil
                span?.finish(cancelled: true)
            }
            do {
                let encode = span?.child(.selectionEncode)
                defer { encode?.finish(failed: true) }
                let copy = try await Task.detached(priority: .userInitiated) { [selection, name] in
                    try selection.prepare(origin: origin, name: name)
                }.value
                encode?.finish()
                guard !Task.isCancelled else { return }
                guard model.activeChat == chat else { throw ClientError("Return to the original conversation.") }
                if save {
                    saving = copy
                } else {
                    try model.commitImport([copy.attachment()], for: chat, parent: span)
                    DesktopTelemetry.interaction(.replyReuse)
                    added()
                }
                span?.finish(cancelled: false)
            } catch {
                span?.finish(failed: true)
                if !Task.isCancelled { failure = error.localizedDescription }
            }
        }
    }
}
