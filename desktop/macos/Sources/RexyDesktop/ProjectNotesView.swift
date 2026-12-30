import SwiftUI
import RexyClient

/// A snapshot for one exact source revision. Only the displayed part can enter the draft.
struct NotePreview {
    let name: String
    let path: String
    let revision: String
    let selector: String?
    var file: FileSnapshot

    static func load(_ reader: ProjectNotes, name: String, path: String,
                     revision: String, entry: ProjectNotes.Entry?) async throws -> Self {
        let text = try await contents(reader, name: name, path: path, revision: revision, selector: entry?.selector)
        let title = entry?.label ?? "Whole note"
        let file = try FileSnapshot("\(name)/\(path)", kind: "Markdown", parts: [DocumentPart(title, text)])
        return Self(name: name, path: path, revision: revision, selector: entry?.selector, file: file)
    }

    static func contents(_ reader: ProjectNotes, name: String, path: String,
                         revision: String, selector: String? = nil) async throws -> String {
        var text = ""
        var offset = 0
        while true {
            try Task.checkCancellation()
            let page = try await reader.read(name, path: path, revision: revision,
                                             selector: selector, offset: offset)
            guard text.utf8.count + page.content.utf8.count <= FileSnapshot.textLimit else {
                throw ClientError("Choose a smaller section of this note.")
            }
            text += page.content
            guard let next = page.nextOffset else { break }
            guard next > offset, next == text.utf8.count else { throw ClientError("Incomplete note. Reload it.") }
            offset = next
        }
        return text
    }

    func checkedCopy(_ reader: ProjectNotes) async throws -> FileSnapshot {
        _ = try await reader.read(name, path: path, revision: revision, selector: selector)
        try Task.checkCancellation()
        return file
    }
}

private extension ProjectNotes.Entry {
    var label: String {
        if let title, !title.isEmpty { return title }
        let number = Int(selector.split(separator: ":").last ?? "") ?? 0
        return "\(kind.capitalized) · Item \(number + 1)"
    }
}

struct ProjectNotesView: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    var back: (() -> Void)?
    var requested: ConnectedNote? = nil
    @State private var destination: SidebarChat?
    @State private var reader: ProjectNotes?
    @State private var workspace: Workspace?
    @State private var aliases = [String]()
    @State private var alias = ""
    @State private var query = ""
    @State private var notes = [ProjectNotes.Note]()
    @State private var after: String?
    @State private var limited = false
    @State private var selected: ProjectNotes.Note?
    @State private var entries = [ProjectNotes.Entry]()
    @State private var more: Int?
    @State private var revision = ""
    @State private var preview: NotePreview?
    @State private var error: String?
    @State private var job: Task<Void, Never>?

    private var sizeWarning: String? {
        guard let file = preview?.file else { return nil }
        let bytes = model.message(with: model.includingFiles([file]))
            .trimmingCharacters(in: .whitespacesAndNewlines).utf8.count
        guard bytes > 4096 else { return nil }
        return "Over the message limit by \(bytes - 4096) bytes. Choose a smaller passage or shorten the draft."
    }

    var body: some View {
        let overflow = sizeWarning
        let warning = error ?? overflow
        return VStack(spacing: 0) {
            HStack(spacing: 12) {
                if let back {
                    Button(action: back) { Image(systemName: "chevron.left") }.iconControl("Back to Library")
                }
                Label("Project notes", systemImage: "doc.text").font(FlightDeck.TypeScale.title)
                Text(model.projectName).foregroundStyle(FlightDeck.muted).lineLimit(1)
                Spacer()
                if job != nil { ProgressView().controlSize(.small) }
                Button(action: { discover() }) { Image(systemName: "arrow.clockwise") }.iconControl("Refresh collections")
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }.padding(16)
            Hairline()
            if aliases.isEmpty && job != nil {
                Text("Looking for registered collections…").frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if aliases.isEmpty {
                ContentUnavailableView("No registered notes", systemImage: "books.vertical",
                    description: Text("Use a collection registered for this project in Rexy’s user settings or with /knowledge init in the terminal. Then refresh."))
            } else {
                HStack(spacing: 0) {
                    browser.frame(width: 310)
                    Rectangle().fill(FlightDeck.rule).frame(width: 1)
                    if let note = selected {
                        detail(note)
                    } else {
                        ContentUnavailableView("Select a note", systemImage: "doc.text",
                            description: Text("Choose a document to preview it or attach one section."))
                    }
                }
            }
            Hairline()
            HStack {
                Text(warning ?? "Read only · Adding a copy to the draft keeps it local until you send.")
                    .foregroundStyle(warning == nil ? FlightDeck.muted : FlightDeck.warning)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer()
                Button("Add to draft", action: attach)
                    .buttonStyle(.borderedProminent)
                    .disabled(preview == nil || overflow != nil || job != nil ||
                              destination != model.activeChat || model.busy || model.editingWebNote)
            }.padding(14)
        }
        .frame(width: min(940, (NSScreen.main?.visibleFrame.width ?? 1060) - 70),
               height: min(620, (NSScreen.main?.visibleFrame.height ?? 760) - 110))
        .foregroundStyle(FlightDeck.text).background(FlightDeck.background)
        .onAppear {
            guard let chat = model.activeChat, model.hasProject, let workspace = model.workspace else {
                error = "Open a project chat to browse notes."
                return
            }
            destination = chat
            self.workspace = workspace
            reader = workspace.projectNotes(in: chat.id)
            discover(requested)
        }
        .onDisappear { job?.cancel() }
    }

    private var browser: some View {
        VStack(alignment: .leading, spacing: 10) {
            Picker("Collection", selection: Binding(get: { alias }, set: { choice in
                alias = choice
                query = ""
                search()
            })) {
                ForEach(aliases, id: \.self) { Text(verbatim: $0).tag($0) }
            }
            HStack {
                TextField("Search text · case sensitive", text: $query)
                    .onChange(of: query) { _, _ in search() }
                if !query.isEmpty {
                    Button { query = "" } label: { Image(systemName: "xmark") }.iconControl("Clear search")
                }
            }
            if notes.isEmpty && job == nil {
                Text(query.isEmpty ? "No Markdown notes" : "No matches").foregroundStyle(FlightDeck.muted)
            }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 5) {
                    ForEach(notes) { note in
                        Button { open(note) } label: {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(verbatim: note.metadata?.title ?? note.path).lineLimit(1).truncationMode(.middle)
                                if note.metadata?.title != nil {
                                    Text(verbatim: note.path).foregroundStyle(FlightDeck.muted).lineLimit(1)
                                }
                                if let line = note.line, let text = note.text {
                                    Text(verbatim: "\(line) · \(text)").lineLimit(3).foregroundStyle(FlightDeck.muted)
                                }
                            }.frame(maxWidth: .infinity, alignment: .leading).padding(9)
                                .background(selected?.id == note.id ? FlightDeck.selection : .clear,
                                            in: RoundedRectangle(cornerRadius: 8)).contentShape(Rectangle())
                        }.buttonStyle(ControlStyle()).help(note.path)
                    }
                    if let after {
                        Button("Show more notes") { search(after: after) }.disabled(job != nil)
                    } else if limited {
                        Text("Partial results. Refine the search or check note access.").foregroundStyle(FlightDeck.warning)
                    }
                }
            }
        }.padding(14)
    }

    private func detail(_ note: ProjectNotes.Note) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text(verbatim: note.path).font(FlightDeck.TypeScale.heading).lineLimit(1).truncationMode(.middle)
                Spacer()
                if let chat = destination, !revision.isEmpty {
                    let source = ConnectedNote(name: alias, path: note.path, revision: revision)
                    let enabled = model.knowledge.notes.contains(source)
                    Toggle("Match whole note", isOn: Binding(get: { enabled }, set: {
                        model.setNote(source, enabled: $0, in: chat)
                    })).toggleStyle(.switch).disabled(model.busy || job != nil)
                        .help("Include relevant passages from this version in future messages in this chat.")
                }
                Button("Reload note") {
                    if note.line != nil { search(reopening: note) }
                    else { open(note) }
                }
            }
            Text("Matching includes relevant passages in this chat. Review or exclude them before sending.")
                .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                Menu {
                    Button("Whole note") { read(note, entry: nil) }
                    ForEach(entries) { entry in
                        Button(entry.label) { read(note, entry: entry) }
                    }
                    if let more {
                        Divider()
                        Button("Load more sections") { outlinePage(note, offset: more) }
                    }
                } label: {
                    Text(preview?.selector.flatMap { id in entries.first { $0.id == id }?.label } ?? "Whole note")
                        .lineLimit(1)
                }.accessibilityLabel("Note section").disabled(revision.isEmpty || job != nil)
                if let preview, preview.file.options.count > 1 {
                    Picker("Part", selection: Binding(get: { preview.file.selected },
                        set: { self.preview?.file.selected = $0 })) {
                        ForEach(preview.file.options.indices, id: \.self) { i in
                            Text(preview.file.options[i].title).tag(i)
                        }
                    }.labelsHidden().frame(maxWidth: 200)
                }
            }
            ScrollView {
                if let preview {
                    Text(verbatim: preview.file.preview).textSelection(.enabled).lineSpacing(4)
                        .frame(maxWidth: .infinity, alignment: .leading).padding(14)
                }
            }.frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: 8))
                .id(preview.map { "\($0.file.id)-\($0.file.selected)" })
        }.padding(16)
    }

    private func run(_ action: @escaping @MainActor (ProjectNotes) async throws -> Void) {
        job?.cancel()
        error = nil
        guard let reader else { return }
        job = Task { @MainActor in
            defer { if !Task.isCancelled { job = nil } }
            do {
                try Task.checkCancellation()
                try await action(reader)
            } catch {
                if !Task.isCancelled { self.error = error.localizedDescription }
            }
        }
    }

    private func discover(_ requested: ConnectedNote? = nil) {
        selected = nil
        preview = nil
        run { reader in
            let names = try await reader.collections()
            try Task.checkCancellation()
            aliases = names
            let preferred = requested?.name ?? alias
            alias = names.contains(preferred) ? preferred : names.first ?? ""
            if let requested, requested.name != alias {
                error = "This collection is no longer available."
                return
            }
            search(opening: requested?.path)
        }
    }

    private func search(after cursor: String? = nil, reopening note: ProjectNotes.Note? = nil, opening path: String? = nil) {
        if cursor == nil {
            notes = []
            after = nil
            limited = false
            selected = nil
            preview = nil
        }
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        run { reader in
            guard !alias.isEmpty else { return }
            if !term.isEmpty { try await Task.sleep(for: .milliseconds(200)) }
            let result = try await reader.results(alias, query: term, after: cursor)
            try Task.checkCancellation()
            notes += result.items
            after = result.nextAfter
            limited = result.truncated || result.incomplete == true
            if let path {
                open(.document(at: path))
            } else if let note {
                if let current = notes.first(where: { $0.id == note.id }) {
                    open(current)
                } else {
                    error = "The search results changed. Select a current match."
                }
            }
        }
    }

    private func open(_ note: ProjectNotes.Note) {
        selected = note
        entries = []
        preview = nil
        revision = ""
        more = nil
        run { reader in
            let outline = try await reader.outline(alias, path: note.path, revision: note.revision,
                                                   at: note.matchOffset)
            try Task.checkCancellation()
            entries = outline.items
            more = outline.nextOffset
            revision = outline.revision
            // Search outlines contain only the matching block and its ancestors.
            let section = entries.last(where: { $0.kind == "section" }) ?? entries.last
            read(note, entry: note.matchOffset == nil ? nil : section)
        }
    }

    private func outlinePage(_ note: ProjectNotes.Note, offset: Int) {
        run { reader in
            let page = try await reader.outline(alias, path: note.path, revision: revision, offset: offset)
            try Task.checkCancellation()
            entries += page.items
            more = page.nextOffset
        }
    }

    private func read(_ note: ProjectNotes.Note, entry: ProjectNotes.Entry?) {
        preview = nil
        run { reader in
            let copy = try await NotePreview.load(reader, name: alias, path: note.path, revision: revision, entry: entry)
            try Task.checkCancellation()
            preview = copy
        }
    }

    private func attach() {
        guard let destination, let preview else { return }
        run { reader in
            let file: FileSnapshot
            do {
                file = try await preview.checkedCopy(reader)
            } catch {
                if !Task.isCancelled {
                    self.preview = nil
                    revision = ""
                }
                throw error
            }
            guard model.workspace === workspace, model.activeChat == destination, !model.editingWebNote else {
                throw ClientError("Return to the original project and reopen this note.")
            }
            try model.commitImport([file], for: destination)
            dismiss()
            model.composerRequest = UUID()
        }
    }
}
