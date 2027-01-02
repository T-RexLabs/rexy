import CryptoKit
import RexyClient
import SwiftUI

extension LibraryItem {
    var isToolCopy: Bool { sourceKind == .terminal || sourceKind == .browser }

    /// Keep only the reviewed message text. Never encode a live selection,
    /// its private label, browser URL or terminal buffer in a Library page.
    static func snapshot(of pin: Annotation, in origin: LibraryOrigin) -> Self? {
        let source: String
        let name: String
        if pin.isTerminalOutput {
            guard !pin.terminalText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            source = "terminal"
            name = "Terminal excerpt"
        } else if let selection = pin.selection, selection.unit == .css {
            source = "browser"
            name = "Browser · " + selection.webRole
        } else {
            return nil
        }
        let text = pin.text
        guard text.utf8.count <= FileSnapshot.textLimit else { return nil }
        let key = SHA256.hash(data: Data((pin.id.uuidString + text).utf8))
        let identity = key.map { String(format: "%02x", $0) }.joined()
        return Self(origin: "\(source)/\(identity)", sequence: 0, part: 0,
                    kind: .document, project: origin.project, conversation: name, name: name,
                    text: text, projectID: origin.projectID,
                    projectHint: origin.standalone ? nil : origin.chat.url.deletingLastPathComponent().lastPathComponent)
    }
}

struct SaveToolSnapshot: View {
    @EnvironmentObject private var model: DesktopModel
    let pin: Annotation
    @State private var item: LibraryItem?
    @State private var saved: String?

    var body: some View {
        let complete = saved == pin.text
        Button {
            guard let chat = model.activeChat else { return }
            let origin = LibraryOrigin(chat: chat, project: model.projectName, title: model.title, standalone: !model.hasProject)
            item = LibraryItem.snapshot(of: pin, in: origin)
        } label: {
            Image(systemName: complete ? "bookmark.fill" : "bookmark")
        }
        .iconControl(complete ? "Saved to Library" : "Save to Library", size: .compact)
        .disabled(model.activeChat == nil || pin.text.utf8.count > FileSnapshot.textLimit)
        .sheet(item: $item) { copy in
            SaveLibraryItem(item: copy, image: nil, fromReply: true) { _ in
                saved = copy.text
                DesktopTelemetry.interaction(.contextSave)
            }.environmentObject(model)
        }
    }
}
