import Foundation
import RexyClient
import SwiftUI

struct FileImportFailure: LocalizedError {
    let url: URL
    let reason: String
    var errorDescription: String? { "\(url.lastPathComponent) — \(reason)" }
}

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

    // Decode away from the UI. No selection is attached until every input has
    // succeeded and the user has reviewed the exact representation.
    func load(excluding omitted: Set<URL> = []) async throws -> [FileSnapshot] {
        guard (1...16).contains(urls.count) else { throw ClientError("Choose between 1 and 16 files.") }
        var snapshots = [FileSnapshot]()
        var budget = 8 * FileSnapshot.textLimit
        var seen = Set<URL>()
        for url in urls where !omitted.contains(url) && seen.insert(url).inserted {
            try Task.checkCancellation()
            do {
                let snapshot = try autoreleasepool {
                    try reference(url) ?? FileSnapshot.read(url, imagesAllowed: imagesAllowed)
                }
                budget -= snapshot.options.reduce(0) { $0 + $1.text.utf8.count }
                budget -= snapshot.fixed?.image?.utf8.count ?? 0
                guard budget >= 0 else { throw ClientError("Choose fewer files at once.") }
                snapshots.append(snapshot)
            } catch {
                throw FileImportFailure(url: url, reason: error.localizedDescription)
            }
        }
        return snapshots
    }
}

struct FileImportSheet: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    let request: FileImport
    @State private var files = [FileSnapshot]()
    @State private var selected = 0
    @State private var issue: String?
    @State private var failedURL: URL?
    @State private var omitted = Set<URL>()

    private func warning(_ all: [Annotation], bytes: Int) -> String? {
        if let issue { return issue }
        if files.contains(where: \.emptyText) { return "Enter text or reset the empty excerpt." }
        if bytes > 4096 { return "Shorten the text, select a smaller section or remove a file." }
        do { try Prompt.validateImages(all.compactMap(\.image)) }
        catch { return error.localizedDescription }
        return nil
    }

    // A previous editor can still deliver a write when its file is removed.
    private func binding(for snapshot: FileSnapshot) -> Binding<FileSnapshot> {
        Binding(get: { files.first { $0.id == snapshot.id } ?? snapshot }, set: { updated in
            if let index = files.firstIndex(where: { $0.id == snapshot.id }) {
                files[index] = updated
                issue = nil
            }
        })
    }

    var body: some View {
        let all = model.includingFiles(files)
        let bytes = model.message(with: all).trimmingCharacters(in: .whitespacesAndNewlines).utf8.count
        let problem = warning(all, bytes: bytes)
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Text("Review attachments").font(FlightDeck.TypeScale.title)
                Spacer()
                if !files.isEmpty {
                    Text("\(bytes) / \(4096) bytes").monospacedDigit()
                        .foregroundStyle(bytes > 4096 ? FlightDeck.warning : FlightDeck.muted)
                        .help("Message text, including your draft. Images have a separate limit.")
                }
            }
            if files.indices.contains(selected) {
                HStack(spacing: 10) {
                    if files.count > 1 {
                        Picker("File", selection: $selected) {
                            ForEach(files.indices, id: \.self) { i in
                                Text(verbatim: "\(i + 1) · \(files[i].name)").tag(i)
                            }
                        }
                        .labelsHidden().accessibilityLabel("File to preview")
                    } else {
                        Text(verbatim: files[selected].name).lineLimit(1).truncationMode(.middle)
                    }
                    Spacer(minLength: 0)
                    if files.count > 1 {
                        Button {
                            let old = selected
                            selected = max(0, selected - 1)
                            files.remove(at: old)
                            issue = nil
                        } label: { Image(systemName: "xmark") }
                        .iconControl("Remove from selection")
                    }
                }
                SnapshotPreview(file: binding(for: files[selected])).id(files[selected].id)
            } else if issue == nil {
                ProgressView("Reading files on this Mac…").frame(maxWidth: .infinity)
            }
            if let problem {
                Text(verbatim: problem).foregroundStyle(FlightDeck.warning).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                if let failedURL, request.urls.contains(where: { !omitted.contains($0) && $0 != failedURL }) {
                    Button("Review remaining files") {
                        omitted.insert(failedURL)
                        self.failedURL = nil
                        issue = nil
                    }
                }
            }
            HStack {
                Text("Nothing is sent until you send the message.")
                    .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                if !files.isEmpty {
                    Button(files.count == 1 ? "Attach" : "Attach \(files.count) files") {
                        do {
                            try model.commitImport(files, for: request.chat)
                            dismiss()
                        } catch { issue = error.localizedDescription }
                    }
                    .keyboardShortcut(.defaultAction)
                    .disabled(problem != nil || model.busy)
                }
            }
        }
        .padding(20)
        .frame(width: 560)
        .background(FlightDeck.field)
        .task(id: omitted) {
            do {
                let loaded = try await request.load(excluding: omitted)
                try Task.checkCancellation()
                files = loaded
            } catch {
                if !Task.isCancelled {
                    failedURL = (error as? FileImportFailure)?.url
                    issue = error.localizedDescription
                }
            }
        }
    }
}

private struct SnapshotPreview: View {
    @Binding var file: FileSnapshot

    var body: some View {
        if let item = file.fixed {
            if let image = item.previewImage {
                Image(nsImage: image).resizable().scaledToFit().frame(maxWidth: .infinity, maxHeight: 230)
                    .accessibilityLabel(item.label)
                Text("\(file.kind) · \(item.label)").lineLimit(2)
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
