import SwiftUI
import RexyClient

struct SaveLibraryItem: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    let item: LibraryItem
    let image: String?
    var fromReply = false
    let saved: (LibraryItem) -> Void
    @State private var filing: LibraryFiling?
    @State private var writing = false

    private var canSave: Bool {
        if fromReply {
            guard let filing else { return false }
            if filing.append { return filing.target != nil && !model.libraryEditing }
            if let existing = filing.existing {
                return filing.groups.contains { $0.id == filing.base && !$0.contains(existing) }
            }
        }
        return !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty &&
            name.count <= 100 && !name.contains(where: \.isNewline)
    }
    @State private var name = ""
    @State private var sections = [LibraryPassages.Passage]()
    @State private var section: Int?

    private var selected: LibraryItem {
        guard let section, sections.indices.contains(section) else { return item }
        let passage = sections[section]
        return LibraryItem(origin: item.origin, sequence: item.sequence, part: section, kind: .section,
                           project: item.project, conversation: item.conversation,
                           name: String(passage.name.prefix(100)), text: passage.text, projectID: item.projectID, projectHint: item.projectHint)
    }
    @State private var error: String?
    @FocusState private var focused: Bool

    var body: some View {
        saveBody
    }

    private var saveBody: some View {
        VStack(alignment: .leading, spacing: FlightDeck.Spacing.panel) {
            Label("Save to Library", systemImage: "bookmark").font(FlightDeck.TypeScale.title)
            if !sections.isEmpty {
                Picker("Save", selection: $section) {
                    Text("Entire reply").tag(Int?.none)
                    ForEach(sections.indices, id: \.self) { i in
                        Text(verbatim: sections[i].name).tag(Optional(i))
                    }
                }.onChange(of: section) { name = selected.name; error = nil }
            }
            if fromReply {
                FilingDestination(item: selected, filing: $filing, error: $error)
            }
            if filing?.append == true {
                Text("Adds this content to the end of the page.").foregroundStyle(FlightDeck.muted)
            } else if filing?.existing == nil {
                TextField("Name", text: $name).focused($focused)
                Text("This copy stays on this Mac even if you delete the conversation.")
                    .foregroundStyle(FlightDeck.muted).fixedSize(horizontal: false, vertical: true)
            }
            if model.hasProject && item.kind != .image && item.origin == model.activeChat?.reference {
                Button("Save to Project Notes…") {
                    model.noteReply = selected.text
                    dismiss()
                    model.runCommand(.projectNotes)
                }
                    .disabled(!DesktopCommand.projectNotes.info(model).enabled)
            }
            if filing?.append == true && model.libraryEditing {
                Text("Finish editing the page first.").foregroundStyle(FlightDeck.warning)
            }
            if let error { Text(error).foregroundStyle(FlightDeck.error) }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button(filing?.append == true ? "Append" : "Save") {
                    var copy = selected
                    copy.name = name.trimmingCharacters(in: .whitespacesAndNewlines)
                    writing = true
                    Task {
                        defer { writing = false }
                        do {
                            let store = try model.libraryStore()
                            if let filing {
                                let result = try await Task.detached { [copy] in try filing.file(copy, in: store) }.value
                                model.libraryReceipt = LibraryReceipt(reply: item.reference, item: result,
                                                                      base: filing.base, appended: filing.append)
                                model.libraryRevision = UUID()
                                if !model.showingLibrary, filing.base != nil { model.refreshKnowledge() }
                                saved(result)
                            } else if !fromReply {
                                saved(try store.save(copy, image: image))
                            }
                            dismiss()
                        } catch { self.error = error.localizedDescription }
                    }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(!canSave)
            }
        }
        .disabled(writing).interactiveDismissDisabled(writing)
        .padding(FlightDeck.Spacing.section).frame(width: 410).background(FlightDeck.field)
        .onAppear {
            if item.kind == .reply { sections = LibraryPassages(item.text).sections }
            name = item.name
            focused = true
        }
    }
}

struct LibraryView: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    @FocusState private var focused: Bool
    @State private var query = ""
    @State private var kind: LibraryItem.Kind?
    @State private var project: String?
    @State private var savedOnly = false
    @AppStorage("desktop.libraryGrid") private var grid = false
    @State private var alphabetical = false
    @State private var linked = [LibraryItem]()
    @State private var saved = [LibraryItem]()
    @State private var origins = [String: SidebarChat]()
    @State private var destination: SidebarChat?
    @State private var selection: String?
    @State private var loading = true
    @State private var incomplete = false
    @State private var error: String?
    @State private var staged = [String: FileSnapshot]()
    @State private var order = [String]()

    private var items: [LibraryItem] {
        let ids = Set(saved.map(\.id))
        return saved + linked.filter { !ids.contains($0.id) }
    }

    private var results: [LibraryItem] {
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let matches = items.filter { item in
            (!savedOnly || item.saved != nil) && (kind == nil || kind == item.kind)
                && (project == nil || project == item.projectKey) && item.matches(term)
        }
        guard alphabetical else { return matches }
        return matches.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    var body: some View {
        Group {
            library
        }.task { await load() }
    }

    private var library: some View {
        let rows = results
        let current = rows.first { $0.id == selection } ?? rows.first
        return VStack(spacing: 0) {
            SearchField(prompt: "Search Library", icon: "books.vertical", query: $query,
                        focused: $focused, navigate: navigate)
            filters
            Hairline()
            if let current {
                HStack(spacing: 0) {
                    browser(rows, current: current)
                    Rectangle().fill(FlightDeck.rule).frame(width: 1)
                    LibraryDetail(item: current, origin: origins[current.origin], stagedFile: staged[current.id],
                                  selecting: !order.isEmpty, destination: destination, onSave: { copy in
                                      saved.insert(copy, at: 0)
                                      selection = copy.id
                                  },
                                  onDelete: { remove(current) },
                                  onStage: { toggle(current, file: $0) },
                                  onAttach: { attach([$0]) })
                        .id(current.id)
                }
            } else if loading {
                ProgressView("Looking for shared files and diagrams…").frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                EmptyPane(title: items.isEmpty ? "Your Library" : "No matching items", icon: "books.vertical",
                    detail: items.isEmpty
                        ? "Sent images, document excerpts and diagrams appear here. Use the bookmark below a reply to keep a copy."
                        : "Try another search or clear the filters.")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            Hairline()
            HStack(spacing: FlightDeck.Spacing.small) {
                if loading { ProgressView().controlSize(.small) }
                Text(rows.count == 1 ? "1 item" : "\(rows.count) items")
                if incomplete { Text("Some items unavailable").foregroundStyle(FlightDeck.warning) }
                if let error { Text(error).foregroundStyle(FlightDeck.error).lineLimit(2) }
                Spacer()
                if !order.isEmpty {
                    Button("Clear") { order = []; staged = [:]; error = nil }
                    Button("Add \(order.count) to draft") { attach(order.compactMap { staged[$0] }) }
                        .buttonStyle(.borderedProminent)
                } else {
                    Text("Current connection · Adding to a draft stays local").foregroundStyle(FlightDeck.muted)
                }
            }.font(FlightDeck.TypeScale.secondary).padding(.horizontal, FlightDeck.Spacing.panel).frame(height: 46)
        }
        .frame(width: min(940, (NSScreen.main?.visibleFrame.width ?? 1060) - 70),
               height: min(620, (NSScreen.main?.visibleFrame.height ?? 760) - 110))
        .foregroundStyle(FlightDeck.text).background(FlightDeck.background)
    }

    private var filters: some View {
        HStack(spacing: FlightDeck.Spacing.row) {
            Picker("Items", selection: $savedOnly) {
                Text("All").tag(false)
                Text("Saved").tag(true)
            }.labelsHidden().pickerStyle(.segmented).frame(width: 142)
            Picker("Type", selection: $kind) {
                Text("All types").tag(LibraryItem.Kind?.none)
                ForEach(LibraryItem.Kind.allCases, id: \.self) { value in
                    Label(value.rawValue, systemImage: value.symbol).tag(Optional(value))
                }
            }.labelsHidden().frame(width: 134)
            Picker("Project", selection: $project) {
                Text("All projects").tag(String?.none)
                ForEach(LibraryProject.choices(items)) { value in
                    Text(verbatim: value.label).tag(Optional(value.id))
                }
            }.labelsHidden().frame(maxWidth: 196)
            if kind != nil || project != nil || savedOnly {
                Button("Reset") { kind = nil; project = nil; savedOnly = false }.buttonStyle(ControlStyle())
            }
            Spacer()
            Button { alphabetical.toggle() } label: {
                Image(systemName: alphabetical ? "clock" : "textformat.abc")
            }.iconControl(alphabetical ? "Show recent first" : "Sort by name")
            Button { grid.toggle() } label: { Image(systemName: grid ? "list.bullet" : "square.grid.2x2") }
                .iconControl(grid ? "List view" : "Grid view")
        }.padding(.horizontal, FlightDeck.Spacing.panel).padding(.bottom, FlightDeck.Spacing.row)
    }

    private func browser(_ rows: [LibraryItem], current: LibraryItem) -> some View {
        ScrollViewReader { reader in
            ScrollView {
                LazyVGrid(columns: Array(repeating: GridItem(.flexible()), count: grid ? 2 : 1), spacing: FlightDeck.Spacing.tight) {
                    ForEach(rows) { item in
                        Button { selection = item.id } label: {
                            HStack(spacing: FlightDeck.Spacing.row) {
                                if !grid { Image(systemName: item.kind.symbol).frame(width: 22).foregroundStyle(FlightDeck.muted) }
                                VStack(alignment: .leading, spacing: FlightDeck.Spacing.compact) {
                                    if grid {
                                        LibraryThumbnail(item: item, origin: origins[item.origin])
                                            .frame(maxWidth: .infinity).frame(height: 80).clipped()
                                            .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: 6))
                                    }
                                    Text(verbatim: item.name).lineLimit(1).truncationMode(.middle)
                                    Text(verbatim: grid || item.name.contains(item.conversation) ? item.project :
                                         item.project + " · " + item.conversation)
                                        .lineLimit(1).font(FlightDeck.TypeScale.secondary)
                                        .foregroundStyle(FlightDeck.muted)
                                }.frame(maxWidth: .infinity, alignment: .leading)
                                if staged[item.id] != nil {
                                    Image(systemName: "checkmark.circle.fill").foregroundStyle(FlightDeck.accent)
                                } else if item.saved != nil {
                                    Image(systemName: "bookmark.fill").foregroundStyle(FlightDeck.muted)
                                }
                            }.padding(FlightDeck.Spacing.row).contentShape(Rectangle())
                                .background(item.id == current.id ? FlightDeck.selection : .clear,
                                            in: RoundedRectangle(cornerRadius: 8))
                        }.buttonStyle(ControlStyle()).id(item.id)
                    }
                }.padding(FlightDeck.Spacing.small)
            }.onChange(of: current.id) { reader.scrollTo(current.id) }
        }.frame(width: grid ? 370 : 308)
    }

    private func navigate(_ key: KeyEquivalent) {
        let rows = results
        guard !rows.isEmpty else { return }
        let index = rows.firstIndex { $0.id == selection } ?? 0
        if key == .return {
            guard destination != nil, !model.busy, !model.editingWebNote else { return }
            let item = rows[index]
            if staged[item.id] != nil {
                order.removeAll { $0 == item.id }
                staged[item.id] = nil
                return
            }
            Task {
                do {
                    let image = try await model.libraryImage(item, origin: origins[item.origin])
                    let file = try item.snapshot(image: image)
                    if file.options.count > 1 { error = "Choose a section in the preview."; return }
                    toggle(item, file: file)
                } catch { self.error = error.localizedDescription }
            }
        } else {
            let next = index + (key == .downArrow ? 1 : -1)
            if rows.indices.contains(next) { selection = rows[next].id }
        }
    }

    private func toggle(_ item: LibraryItem, file: FileSnapshot) {
        error = nil
        if staged.removeValue(forKey: item.id) != nil {
            order.removeAll { $0 == item.id }
        } else {
            do {
                try Prompt.validateImages(staged.values.compactMap { $0.fixed?.image } + [file.fixed?.image].compactMap { $0 })
                order.append(item.id)
                staged[item.id] = file
            } catch { self.error = error.localizedDescription }
        }
    }

    private func remove(_ item: LibraryItem) {
        do {
            try model.libraryStore().delete(item)
            model.refreshKnowledge()
            saved.removeAll { $0.id == item.id }
            staged[item.id] = nil
            order.removeAll { $0 == item.id }
            error = nil
        } catch { self.error = error.localizedDescription }
    }

    private func attach(_ files: [FileSnapshot]) {
        guard let destination, !model.editingWebNote else { return }
        do {
            try model.commitImport(files, for: destination)
            dismiss()
            model.composerRequest = UUID()
        } catch {
            let bytes = model.message(with: model.includingFiles(files)).utf8.count
            self.error = bytes > 4096 ? "Over the message limit by \(bytes - 4096) bytes. Choose less text." : error.localizedDescription
        }
    }

    private func load() async {
        destination = model.activeChat
        let sources = model.libraryOrigins()
        origins = Dictionary(sources.map { ($0.chat.reference, $0.chat) }, uniquingKeysWith: { first, _ in first })
        defer { loading = false }
        do {
            let store = try model.libraryStore()
            let entries = try await Task.detached { try store.entries() }.value
            let records = Dictionary(sources.map { ($0.chat.reference, $0) }, uniquingKeysWith: { first, _ in first })
            saved = entries.items.map { $0.resolvingProject(in: records) }
            incomplete = entries.incomplete
        } catch { self.error = error.localizedDescription }
        for source in sources {
            if Task.isCancelled { return }
            do {
                let found = try await model.libraryItems(source)
                if !found.isEmpty { linked += found }
            } catch { incomplete = true }
        }
    }
}

extension DesktopModel {
    func libraryImage(_ item: LibraryItem, origin: SidebarChat?) async throws -> String? {
        guard item.kind == .image else { return nil }
        if item.saved != nil {
            let store = try libraryStore()
            return try await Task.detached { try store.image(item) }.value
        }
        guard let origin, origin.reference == item.origin else { throw ClientError("Original chat unavailable.") }
        return try await storedImage(origin, sequence: item.sequence, index: item.part)
    }
}
