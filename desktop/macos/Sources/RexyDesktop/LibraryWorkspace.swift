import SwiftUI
import RexyClient

struct LibraryWorkspace: View {
    @EnvironmentObject private var model: DesktopModel
    @ObservedObject var location: LibraryLocation
    let headerHeight: CGFloat
    let inset: CGFloat
    @AppStorage("desktop.libraryCards") private var grid = false
    @State private var tree = PageTree([])
    @State private var saved = [LibraryItem]()
    @State private var linked = [LibraryItem]()
    @State private var groups = [KnowledgeCollection]()
    @State private var origins = [String: SidebarChat]()
    @State private var editing: LibraryItem?
    @State private var properties: LibraryItem?
    @State private var naming: KnowledgeCollection?
    @State private var deleting = false
    @State private var loading = true
    @State private var loaded = false
    @State private var incomplete = false
    @State private var failure: String?
    @State private var revision = UUID()
    @State private var importing = false
    @State private var staged = [String: FileSnapshot]()
    @State private var order = [String]()

    private var base: KnowledgeCollection? { groups.first { $0.id == location.base } }
    private var items: [LibraryItem] {
        let ids = Set(saved.map(\.id))
        return saved + linked.filter { !ids.contains($0.id) }
    }
    private var document: LibraryItem? { items.first { $0.id == location.document } }

    private var members: [LibraryItem] { saved.filter { base?.contains($0) == true } }

    var body: some View {
        VStack(spacing: 0) {
            header
            Hairline()
            if let editing, let store = try? model.libraryStore() {
                LibraryEditor(item: editing, store: store, saved: remember) {
                    self.editing = nil
                    model.libraryEditing = false
                }
            } else if location.page == .project {
                ProjectNotesView(requested: model.requestedNote, reply: model.noteReply)
                    .onDisappear {
                        model.requestedNote = nil
                        model.noteReply = nil
                    }
            } else if let document {
                detail(document)
            } else if location.page == .bases, location.base == nil {
                bases
            } else if location.base != nil && base == nil {
                if loading { ProgressView() }
                else { ContentUnavailableView("Knowledge base unavailable", systemImage: "books.vertical") }
            } else {
                catalog
            }
            if let failure {
                HStack {
                    Text(failure).foregroundStyle(FlightDeck.warning).textSelection(.enabled)
                    Spacer()
                    Button("Dismiss") { self.failure = nil }
                }.padding(12)
            }
            if !order.isEmpty && !model.libraryEditing && editing == nil {
                HStack {
                    Text("\(order.count) selected")
                    Spacer()
                    Button("Clear") { order = []; staged = [:] }
                    Button("Add to draft") { attach(order.compactMap { staged[$0] }) }
                        .buttonStyle(.borderedProminent)
                }.padding(14)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .foregroundStyle(FlightDeck.text).background(FlightDeck.background)
        .task(id: revision) { await load() }
        .onChange(of: model.libraryRevision) { revision = UUID() }
        .onChange(of: location.document) { _, value in
            if value == nil { editing = nil }
        }
        .onChange(of: location.page) { old, page in
            if old == .project || page == .all { revision = UUID() }
        }
        .onChange(of: location.base) { _, value in
            tree = PageTree(members)
            if value != nil { revision = UUID() }
        }
        .sheet(item: $properties) { item in
            if let page = item.page {
                PagePropertiesEditor(item: item, tree: tree, page: page) { changes in
                    remember(try model.libraryStore().update(item, title: item.name, text: item.text, properties: changes))
                }
            }
        }
        .sheet(item: $naming) { group in
            CollectionNameEditor(group: group) { changed in
                try update(changed)
                location.open(.bases, base: changed.id)
            }
        }
        .alert("Delete knowledge base?", isPresented: $deleting) {
            Button("Cancel", role: .cancel) {}
            Button("Delete", role: .destructive) {
                guard let base else { return }
                do {
                    try commit(groups.filter { $0.id != base.id })
                    location.open(.bases)
                } catch { failure = error.localizedDescription }
            }
        } message: { Text("Sources stay in your Library. Chats stop using this knowledge base.") }
    }

    private var header: some View {
        HStack(spacing: 12) {
            if !model.showsSidebar {
                PanelButton(icon: "sidebar.left", title: "Show sidebar", action: model.toggleSidebar)
            }
            if location.document != nil || location.page != .all {
                Button {
                    if location.document != nil {
                        editing = nil
                        location.back()
                    } else if location.adding {
                        location.adding = false
                        location.clearFilters()
                    } else if location.base != nil { location.open(.bases) }
                    else { location.open(.all) }
                } label: { Image(systemName: "chevron.left") }.iconControl("Back")
            }
            Text(base?.name ?? (location.page == .bases ? "Knowledge bases" : "Library"))
                .font(FlightDeck.TypeScale.title).lineLimit(1)
            if loading || importing { ProgressView().controlSize(.small) }
            Spacer()
            if location.page == .all && location.document == nil {
                Button("Knowledge bases") { location.open(.bases) }
                if model.hasProject {
                    Button("Project notes") { model.runCommand(.projectNotes) }
                        .disabled(!DesktopCommand.projectNotes.info(model).enabled)
                }
            }
            if location.document == nil && location.page != .project && !location.adding {
                if location.page == .bases && base == nil {
                    Button("Restore base…", action: restore).disabled(!loaded || importing)
                    Button("New base") { naming = KnowledgeCollection(name: "") }.disabled(!loaded)
                } else {
                    Button("Import…", action: importSource).disabled(!loaded || importing)
                        .help("Import a local text copy or image")
                    Button(action: { create() }) { Label("New note", systemImage: "plus") }.disabled(!loaded)
                }
            }
            Button { model.showingLibrary = false } label: {
                Image(systemName: "xmark")
            }.iconControl("Return to conversation")
        }
        .disabled(model.libraryEditing)
        .buttonStyle(ControlStyle())
        .padding(.leading, inset + 18).padding(.trailing, 14)
        .frame(height: headerHeight).background(TitleDragArea())
    }

    private var bases: some View {
        VStack(spacing: 12) {
            search
            let rows = groups.filter { location.query.isEmpty || $0.name.localizedStandardContains(location.query) }
            if rows.isEmpty {
                ContentUnavailableView(groups.isEmpty ? "Create a knowledge base" : "No matching bases",
                    systemImage: "books.vertical",
                    description: Text("Group notes and saved items to ask questions across conversations."))
            } else {
                ScrollView {
                    LazyVStack(spacing: 4) {
                        ForEach(rows) { group in
                            Button { location.open(.bases, base: group.id) } label: {
                                HStack(spacing: 12) {
                                    Image(systemName: "books.vertical").foregroundStyle(FlightDeck.accent)
                                    Text(verbatim: group.name).font(FlightDeck.TypeScale.heading)
                                    Spacer()
                                    if let chat = model.activeChat, model.enabledCollections(in: chat).contains(group.id) {
                                        Text("In this chat").foregroundStyle(FlightDeck.inlineCode)
                                    }
                                    Text(group.members.count == 1 ? "1 source" : "\(group.members.count) sources")
                                        .foregroundStyle(FlightDeck.muted)
                                    Image(systemName: "chevron.right")
                                }.padding(16).background(FlightDeck.field, in: RoundedRectangle(cornerRadius: 10))
                            }.buttonStyle(ControlStyle())
                        }
                    }.padding(.horizontal, 22)
                }
            }
        }.padding(.top, 16)
    }

    private var search: some View {
        HStack {
            Image(systemName: "magnifyingglass").foregroundStyle(FlightDeck.muted)
            TextField("Search \(base?.name ?? (location.page == .bases ? "knowledge bases" : "Library"))",
                      text: $location.query).textFieldStyle(.plain)
                .help(base == nil ? "Search Library" : "Combine tag:agents status:published and under:\"Page name\"")
            if !location.query.isEmpty {
                Button { location.query = "" } label: { Image(systemName: "xmark.circle.fill") }.iconControl("Clear search")
            }
        }.padding(10).background(FlightDeck.field, in: RoundedRectangle(cornerRadius: 9))
            .padding(.horizontal, 22)
    }

    private var catalog: some View {
        let rows = location.results(items, groups: groups, tree: tree)
        return VStack(spacing: 12) {
            if let base {
                let members = saved.filter { base.contains($0) }
                let available = Set(members.filter { $0.kind != .image && !$0.text.isEmpty }.map(\.digest))
                BaseControls(group: base, location: location, available: available,
                             backup: { backup(base) }, rename: { naming = base }, remove: { deleting = true })
                if !location.adding {
                    let problems = tree.issues
                    if !problems.isEmpty {
                        Text(problems.sorted().joined(separator: " · ")).foregroundStyle(FlightDeck.warning)
                    }
                }
                if members.count < base.members.count {
                    Text("\(base.members.count - members.count) sources unavailable").foregroundStyle(FlightDeck.warning)
                }
            }
            search
            filters
            if base != nil, !location.adding,
               (try? PageQuery.parse(location.query, tree: tree, tags: location.tags,
                                    status: location.status, under: location.under)) == nil {
                Text("Check your filters. Use a unique page name or ID for parent and under.")
                    .foregroundStyle(FlightDeck.warning)
            } else if rows.isEmpty {
                ContentUnavailableView(location.adding ? "No more saved items" : "No items here",
                    systemImage: "books.vertical",
                    description: Text(location.adding ? "Save a copy in Library first, or clear your filters." :
                        "Create a note, save a reply or change your filters."))
            } else {
                ScrollView {
                    LazyVGrid(columns: [grid ? GridItem(.adaptive(minimum: 200, maximum: 320)) : GridItem(.flexible())],
                              spacing: grid ? 14 : 2) {
                        ForEach(rows) { item in
                            row(item).id(item.id)
                        }
                    }.scrollTargetLayout().padding(.horizontal, 22).padding(.bottom, 12)
                }.scrollPosition(id: $location.anchor)
            }
            Hairline()
            HStack {
                Text(rows.count == 1 ? "1 item" : "\(rows.count) items")
                if incomplete { Text("Check unavailable pages for duplicate IDs or invalid YAML").foregroundStyle(FlightDeck.warning) }
                Spacer()
                if location.filter != nil || location.kind != nil || location.project != nil || location.savedOnly
                    || !location.tags.isEmpty || location.status != nil || location.under != nil {
                    Button("Reset filters") { location.clearFilters() }.buttonStyle(ControlStyle())
                }
                if !location.selection.isEmpty {
                    Button("Clear selection") { location.selection = [] }
                }
                Button { revision = UUID() } label: { Image(systemName: "arrow.clockwise") }
                    .iconControl("Refresh Library").disabled(loading)
            }.font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                .padding(.horizontal, 22).padding(.bottom, 12)
        }.padding(.top, base == nil ? 16 : 0)
    }

    private var filters: some View {
        HStack(spacing: 10) {
            Picker("Project", selection: $location.project) {
                Text("All projects").tag(String?.none)
                ForEach(Set(items.map(\.project)).sorted(), id: \.self) { Text($0).tag(Optional($0)) }
            }.labelsHidden().frame(maxWidth: 165)
            Picker("Type", selection: $location.kind) {
                Text("All types").tag(LibraryItem.Kind?.none)
                ForEach(LibraryItem.Kind.allCases, id: \.self) { Text($0.rawValue).tag(Optional($0)) }
            }.labelsHidden().frame(maxWidth: 125)
            if base != nil && !location.adding { PageFilters(location: location, members: members) }
            if base == nil {
                Picker("Knowledge base", selection: $location.filter) {
                    Text("All bases").tag(UUID?.none)
                    ForEach(groups) { Text($0.name).tag(Optional($0.id)) }
                }.labelsHidden().frame(maxWidth: 150)
            }
            Spacer()
            Menu {
                if base == nil { Toggle("Saved only", isOn: $location.savedOnly) }
                Picker("Sort by", selection: $location.sort) {
                    ForEach(LibrarySort.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                }
                Button("Reset filters") { location.clearFilters() }
            } label: { Label(location.savedOnly ? "Saved" : location.sort.rawValue, systemImage: "arrow.up.arrow.down") }
                .fixedSize()
            Button { grid.toggle() } label: { Image(systemName: grid ? "list.bullet" : "square.grid.2x2") }
                .iconControl(grid ? "List view" : "Grid view")
        }.padding(.horizontal, 22)
    }

    private func subtitle(_ item: LibraryItem) -> String {
        if let page = item.page, tree.pages[page.id] != nil {
            let path = tree.ancestors(page.id).map(\.name)
            if !path.isEmpty { return path.joined(separator: " / ") }
            if page.parent != nil { return "Parent unavailable" }
            let count = tree.subpages(page.id).count
            if count > 0 { return count == 1 ? "1 subpage" : "\(count) subpages" }
        }
        return item.isNote ? "Library note" : item.project + (item.saved == nil ? " · Linked" : " · Saved")
    }

    private func row(_ item: LibraryItem) -> some View {
        HStack(spacing: 8) {
            if base != nil && !location.adding && item.kind != .image && !item.text.isEmpty {
                Toggle("Select " + item.name, isOn: Binding(get: { location.selection.contains(item.digest) }, set: { on in
                    if on { location.selection.insert(item.digest) } else { location.selection.remove(item.digest) }
                })).labelsHidden().toggleStyle(.checkbox)
            }
            Button { location.document = item.id } label: {
                VStack(alignment: .leading, spacing: 8) {
                    if grid {
                        LibraryThumbnail(item: item, origin: origins[item.origin])
                            .frame(maxWidth: .infinity).frame(height: 110).clipped()
                    }
                    HStack(spacing: 10) {
                        Image(systemName: item.kind.symbol).foregroundStyle(FlightDeck.inlineCode)
                        VStack(alignment: .leading, spacing: 4) {
                            Text(verbatim: item.name).lineLimit(1).truncationMode(.middle)
                            Text(verbatim: subtitle(item))
                                .font(FlightDeck.TypeScale.secondary).lineLimit(1).foregroundStyle(FlightDeck.muted)
                        }
                        Spacer()
                        if staged[item.id] != nil { Image(systemName: "checkmark.circle.fill") }
                        if !grid, let date = item.modified ?? item.saved {
                            Text(date, style: .date).font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                        }
                        if base != nil && !grid {
                            Text(item.kind == .image ? "Attach only" : item.text.isEmpty ? "Empty" : "Ready")
                                .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                        }
                    }
                }.contentShape(Rectangle())
            }.buttonStyle(ControlStyle())
            if let base {
                Button { membership(item, in: base, include: location.adding) } label: {
                    Image(systemName: location.adding ? "plus.circle" : "minus.circle")
                }.iconControl(location.adding ? "Add source" : "Remove from knowledge base")
            }
        }.padding(12).background(grid ? FlightDeck.field : .clear, in: RoundedRectangle(cornerRadius: 10))
    }

    private func pageNavigation(_ item: LibraryItem) -> PageNavigation? {
        guard let base, let page = item.page, base.contains(item) else { return nil }
        return PageNavigation(tree: tree, item: item, page: page, base: base, follow: location.follow,
                              create: { create(parent: page.id) }, properties: { properties = item },
                              edit: { edit(item) }, selecting: !order.isEmpty)
    }

    private func detail(_ item: LibraryItem) -> some View {
        LibraryDetail(item: item, origin: origins[item.origin], stagedFile: staged[item.id],
                      selecting: !order.isEmpty, destination: model.activeChat, onSave: remember,
                      onDelete: { remove(item) }, onStage: { stage(item, file: $0) },
                      onAttach: { attach([$0]) }, leave: { model.showingLibrary = false },
                      navigation: pageNavigation(item), edit: { edit(item) }, groups: groups,
                      membership: { group, include in membership(item, in: group, include: include) },
                      openPage: { id in
                          if let target = tree.pages[id] { location.follow(target) }
                          else { failure = "This page is unavailable in this base." }
                      })
            .id(item.id + (item.page?.revision ?? ""))
    }

    private func edit(_ item: LibraryItem) {
        editing = item
    }

    private func backup(_ base: KnowledgeCollection) {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.prompt = "Back up here"
        panel.message = "Create a new folder of Markdown pages and saved images. Imported documents contain extracted text only."
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let name = base.name.replacingOccurrences(of: "/", with: "-").replacingOccurrences(of: ":", with: "-")
        let destination = url.appendingPathComponent("Backup - " + name + " - " + String(UUID().uuidString.prefix(6)))
        importing = true
        Task {
            defer { importing = false }
            do {
                let store = try model.libraryStore()
                try await Task.detached { try store.backup(base, to: destination) }.value
                NSWorkspace.shared.activateFileViewerSelecting([destination])
            } catch { failure = error.localizedDescription }
        }
    }

    private func restore() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.message = "Choose the backup folder containing index.md. This creates a separate base without chat access."
        panel.prompt = "Restore"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        importing = true
        Task {
            defer { importing = false }
            do {
                let store = try model.libraryStore()
                let restored = try await Task.detached { try store.restore(from: url) }.value
                location.open(.bases, base: restored.id)
                revision = UUID()
            } catch { failure = error.localizedDescription }
        }
    }

    private func importSource() {
        let panel = NSOpenPanel()
        panel.prompt = "Import"
        panel.message = "Keep a local copy of the extracted text or image. The original file stays unchanged."
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let destination = base ?? groups.first(where: { $0.id == location.filter })
        let connection = model.connectionKey
        let page = location.page
        importing = true
        Task {
            defer { importing = false }
            do {
                let file = try await Task.detached { try FileSnapshot.read(url, imagesAllowed: true) }.value
                guard connection == model.connectionKey, model.showingLibrary,
                      location.page == page, location.document == nil, editing == nil,
                      (base ?? groups.first(where: { $0.id == location.filter })) == destination else { return }
                let copy = try model.libraryStore().importFile(file)
                remember(copy)
                location.clearFilters()
                location.notesOnly = false
                if let destination { membership(copy, in: destination, include: true) }
            } catch { failure = error.localizedDescription }
        }
    }

    private func create(parent: UUID? = nil) {
        do {
            var note = LibraryItem.note("Untitled")
            note.page = PageProperties(parent: parent)
            let item = try model.libraryStore().save(note, image: nil)
            if parent != nil { location.follow(item) }
            remember(item)
            if let group = base ?? groups.first(where: { $0.id == location.filter }) {
                membership(item, in: group, include: true)
            }
            location.clearFilters()
            edit(item)
        } catch { failure = error.localizedDescription }
    }

    private func remember(_ item: LibraryItem) {
        saved.removeAll { $0.id == item.id }
        saved.insert(item, at: 0)
        tree = PageTree(members)
        location.document = item.id
        if let chat = model.activeChat, !model.enabledCollections(in: chat).isEmpty {
            model.refreshKnowledge()
        }
    }

    private func membership(_ item: LibraryItem, in group: KnowledgeCollection, include: Bool) {
        var changed = group
        changed.set(item, included: include)
        do {
            try update(changed)
            location.selection.remove(item.digest)
        } catch { failure = error.localizedDescription }
    }

    private func update(_ changed: KnowledgeCollection) throws {
        var next = groups
        if let index = next.firstIndex(where: { $0.id == changed.id }) { next[index] = changed }
        else { next.append(changed) }
        try commit(next)
    }

    private func commit(_ next: [KnowledgeCollection]) throws {
        let store = try model.libraryStore()
        guard try store.collections() == groups else { throw ClientError("Knowledge bases changed. Refresh Library.") }
        try store.writeCollections(next)
        groups = next
        tree = PageTree(members)
        model.refreshKnowledge()
    }

    private func remove(_ item: LibraryItem) {
        do {
            let store = try model.libraryStore()
            try store.delete(item)
            saved.removeAll { $0.id == item.id }
            location.back()
            location.selection.remove(item.digest)
            staged[item.id] = nil
            order.removeAll { $0 == item.id }
            model.refreshKnowledge()
            groups = try store.collections()
            tree = PageTree(members)
        } catch { failure = error.localizedDescription }
    }

    private func stage(_ item: LibraryItem, file: FileSnapshot) {
        if staged.removeValue(forKey: item.id) != nil {
            order.removeAll { $0 == item.id }
        } else {
            order.append(item.id)
            staged[item.id] = file
        }
    }

    private func attach(_ files: [FileSnapshot]) {
        guard let chat = model.activeChat else { return }
        do {
            try model.commitImport(files, for: chat)
            model.showingLibrary = false
        } catch { failure = error.localizedDescription }
    }

    private func load() async {
        loading = true
        incomplete = false
        defer { if !Task.isCancelled { loading = false } }
        let sources = model.libraryOrigins()
        origins = Dictionary(sources.map { ($0.chat.reference, $0.chat) }, uniquingKeysWith: { first, _ in first })
        do {
            let store = try model.libraryStore()
            let (catalog, entries) = try await Task.detached { try (store.collections(), store.entries()) }.value
            guard !Task.isCancelled else { return }
            groups = catalog
            saved = entries.items
            tree = PageTree(members)
            model.refreshKnowledge()
            loaded = true
            incomplete = entries.incomplete
        } catch { failure = error.localizedDescription }
        if location.page != .all {
            if document == nil { location.document = nil }
            return
        }
        linked = []
        for source in sources {
            if Task.isCancelled { return }
            do {
                let found = try await model.libraryItems(source)
                guard !Task.isCancelled else { return }
                if !found.isEmpty { linked += found }
            } catch { incomplete = true }
        }
        if !Task.isCancelled && document == nil { location.document = nil }
    }
}
