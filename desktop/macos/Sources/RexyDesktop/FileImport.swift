import Foundation
import RexyClient
import SwiftUI

struct FileImport: Identifiable, Sendable {
    let id = UUID()
    let chat: SidebarChat
    let urls: [URL]
    let project: URL?
    let imagesAllowed: Bool

    func reference(_ url: URL) -> FileSnapshot? {
        guard url.isFileURL, let project, !FileSnapshot.binaryExtensions.contains(url.pathExtension.lowercased()),
              !FileSnapshot.privateName(url.lastPathComponent) else { return nil }
        let base = project.resolvingSymlinksInPath().standardizedFileURL
        let resolved = url.resolvingSymlinksInPath().standardizedFileURL
        guard !FileSnapshot.privateName(resolved.lastPathComponent),
              !FileSnapshot.binaryExtensions.contains(resolved.pathExtension.lowercased()),
              resolved.pathComponents.starts(with: base.pathComponents) else { return nil }
        let relative = resolved.pathComponents.dropFirst(base.pathComponents.count).joined(separator: "/")
        guard let file = WorkspaceReference.file(relative, root: base) else { return nil }
        return FileSnapshot(relative, kind: "Project reference", fixed: Annotation(tabID: UUID(), file: file, path: relative))
    }

    nonisolated func read(_ url: URL) async throws -> FileSnapshot {
        try await Task.detached(priority: .userInitiated) {
            try autoreleasepool {
                try reference(url) ?? FileSnapshot.read(url, imagesAllowed: imagesAllowed)
            }
        }.value
    }
}

struct SnapshotPreview: View {
    @Binding var file: FileSnapshot

    var body: some View {
        if let item = file.fixed {
            if let image = item.previewImage {
                Image(nsImage: image).resizable().scaledToFit().frame(maxWidth: .infinity, maxHeight: 230)
                    .accessibilityLabel(item.label)
                Text("\(file.kind) · \(item.label)").lineLimit(2)
                if !item.note.isEmpty { Text(verbatim: item.note).textSelection(.enabled) }
            } else {
                Text("Path only. Rexy can read this file using project tools.")
            }
        } else {
            HStack {
                Text(file.kind).font(FlightDeck.TypeScale.label)
                Spacer()
                if file.options.count > 1 {
                    Picker("Section", selection: $file.selected) {
                        ForEach(file.options.indices, id: \.self) { index in
                            Text(verbatim: file.options[index].title).tag(index)
                        }
                    }
                    .labelsHidden().accessibilityLabel("Section to attach")
                } else {
                    Text(verbatim: file.options[0].title).foregroundStyle(FlightDeck.muted)
                }
            }
            let section = file.selected
            TextEditor(text: Binding(get: { file.edits[section] ?? file.options[section].text },
                                     set: { file.edits[section] = $0 }))
                .id(file.selected).font(FlightDeck.TypeScale.code)
                .scrollContentBackground(.hidden).padding(8)
                .background(FlightDeck.background, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
                .frame(height: 208)
                .accessibilityLabel("Text to attach")
            HStack {
                Text(file.options.count > 1
                     ? "Only this section will be attached. Edit it to share less."
                     : "Edit this text to share less. Your file stays unchanged.")
                    .foregroundStyle(FlightDeck.muted)
                Spacer()
                if file.edits[file.selected] != nil {
                    Button("Reset text") { file.edits[file.selected] = nil }
                }
            }
            .font(FlightDeck.TypeScale.secondary)
        }
    }
}

// Only unresolved selections live here. They are never serialized into a prompt or tab history.
@MainActor @Observable
final class PendingFile: Identifiable {
    let id = UUID()
    let url: URL
    var snapshot: FileSnapshot?
    var issue: String?

    init(_ url: URL) { self.url = url }
}

extension DesktopModel {
    var hasUnresolvedFiles: Bool { fileImport != nil || !tabs.pendingFiles.isEmpty }

    func openChatFiles(_ selection: String? = nil) {
        revealWorkspace()
        if let selection {
            tabs.attachmentQuery = ""
            tabs.attachmentSelection = selection
        }
        tabs.show(.attachments)
    }

    func importFiles(_ request: FileImport) async {
        defer { if fileImport?.id == request.id { fileImport = nil } }
        let owner = tabs
        func current() -> Bool {
            !Task.isCancelled && fileImport?.id == request.id && activeChat == request.chat && owner === tabs
        }
        guard current() else { return }
        let span = DesktopTelemetry.begin(.attachmentImport)
        var failed = false
        defer { span?.finish(cancelled: !current(), failed: failed, rows: request.urls.count) }
        var budget = 8 * FileSnapshot.textLimit
        for item in owner.pendingFiles { budget -= item.snapshot?.storageBytes ?? 0 }
        var first: UUID?
        for url in request.urls {
            let item = PendingFile(url)
            let read = span?.child(.attachmentRead)
            do {
                let snapshot = try await request.read(url)
                read?.finish(cancelled: !current())
                guard current() else { return }
                guard snapshot.storageBytes <= budget else { throw ClientError("Finish other files first, then retry.") }
                if !snapshot.needsSelection {
                    do {
                        try commitImport([snapshot], for: request.chat, parent: span)
                        continue
                    } catch {
                        // Text over the limit can be edited. Show the live shortfall instead of a stale error.
                        if snapshot.fixed != nil { item.issue = error.localizedDescription }
                    }
                }
                item.snapshot = snapshot
                budget -= snapshot.storageBytes
            } catch {
                read?.finish(cancelled: !current(), failed: true)
                guard current() else { return }
                item.issue = error.localizedDescription
            }
            if item.issue != nil { failed = true }
            owner.pendingFiles.append(item)
            if first == nil { first = item.id }
        }
        if let first { openChatFiles(first.uuidString) }
    }
}

extension FileSnapshot {
    var storageBytes: Int {
        options.reduce(fixed?.image?.utf8.count ?? 0) { $0 + $1.text.utf8.count }
    }

    var needsSelection: Bool {
        guard fixed == nil else { return false }
        return kind == "ZIP" || options.count > 1
    }
}
