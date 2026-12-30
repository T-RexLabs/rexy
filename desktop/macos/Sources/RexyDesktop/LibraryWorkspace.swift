import SwiftUI
import RexyClient

struct LibraryWorkspace: View {
    @EnvironmentObject private var model: DesktopModel
    @ObservedObject var location: LibraryLocation
    let headerHeight: CGFloat
    let inset: CGFloat
    @AppStorage("desktop.libraryCards") private var grid = false
    @State private var index = LibraryCatalog()
    @State private var linked = [LibraryItem]()
    @State private var discovering = false
    @State private var discovered = false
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

    private var groups: [KnowledgeCollection] { index.groups }
    private var scope: LibraryScope? { index.scope(location.base ?? location.filters.filter) }
    private var base: KnowledgeCollection? { scope?.group }
    private var document: LibraryItem? {
        guard let id = location.document else { return nil }
        return index.items.first { $0.id == id }
    }

    private func pageScope(_ item: LibraryItem) -> LibraryScope? {
        guard item.page != nil else { return nil }
        if let scope { return scope.group.contains(item) ? scope : nil }
        if let selected = index.scope(location.documentBase), selected.group.contains(item) { return selected }
        return index.scope(groups.first(where: { $0.contains(item) })?.id)
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            Hairline()
            if let editing, let store = try? model.libraryStore() {
                LibraryEditor(item: editing, store: store, saved: remember) {
                    self.editing = nil
                    model.libraryEditing = false
                }
            } else if !loaded && loading {
                ProgressView().frame(maxHeight: .infinity)
            } else if location.page == .project {
                ProjectNotesView(requested: model.requestedNote, reply: model.noteReply)
                    .onDisappear {
                        model.requestedNote = nil
                        model.noteReply = nil
                    }
            } else if let document {
                detail(document)
            } else if location.document != nil {
                if loading || discovering { ProgressView() }
                else { ContentUnavailableView("Item unavailable", systemImage: "doc.questionmark") }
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
            if old == .project { revision = UUID() }
            if page == .all && loaded && !discovered && !discovering { discovering = true }
        }
        .task(id: discovering) {
            if discovering { await discoverLinked() }
        }
        .sheet(item: $properties) { item in
            if let page = item.page, let context = pageScope(item) {
                PagePropertiesEditor(item: item, tree: context.tree, page: page) { changes in
                    remember(try model.libraryStore().update(item, title: item.name, text: item.text, properties: changes))
                }
            }
        }
        .sheet(item: $naming) { group in
            CollectionNameEditor(group: group) { changed in
                try update(changed)
                if location.base == nil && location.filters.filter == nil { location.visit(.bases, base: changed.id) }
            }
        }
        .alert("Delete knowledge base?", isPresented: $deleting) {
            Button("Cancel", role: .cancel) {}
            Button("Delete", role: .destructive) {
                guard let base else { return }
                do {
                    try commit(groups.filter { $0.id != base.id })
                    if location.base != nil { location.back() } else { location.selectBase(nil) }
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
                    editing = nil
                    location.back()
                } label: { Image(systemName: "chevron.left") }.iconControl("Back")
            }
            Text(base?.name ?? (location.page == .bases ? "Knowledge bases" : "Library"))
                .font(FlightDeck.TypeScale.title).lineLimit(1)
            if let document, base == nil, let context = pageScope(document) {
                let memberships = groups.filter { $0.contains(document) }
                if memberships.count > 1 {
                    Picker("Page context", selection: Binding(get: { context.group.id }, set: { location.documentBase = $0 })) {
                        ForEach(memberships) { Text($0.name).tag($0.id) }
                    }.labelsHidden().frame(maxWidth: 200)
                } else {
                    Text(context.group.name).foregroundStyle(FlightDeck.muted).lineLimit(1)
                }
            }
            if loading || importing || (discovering && location.page == .all && base == nil) { ProgressView().controlSize(.small) }
            Spacer()
            if location.page == .all && location.document == nil {
                Button("Knowledge bases") { location.visit(.bases) }
                if model.hasProject {
                    Button("Project notes") { location.visit(.project) }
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
            let rows = groups.filter { location.filters.query.isEmpty || $0.name.localizedStandardContains(location.filters.query) }
            if rows.isEmpty {
                ContentUnavailableView(groups.isEmpty ? "Create a knowledge base" : "No matching bases",
                    systemImage: "books.vertical",
                    description: Text("Group notes and saved items to ask questions across conversations."))
            } else {
                ScrollView {
                    LazyVStack(spacing: 4) {
                        ForEach(rows) { group in
                            Button { location.visit(.bases, base: group.id) } label: {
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
                      text: $location.filters.query).textFieldStyle(.plain)
                .help(base == nil ? "Search Library" : "Combine tag:agents status:published and under:\"Page name\"")
            if !location.filters.query.isEmpty {
                Button { location.filters.query = "" } label: { Image(systemName: "xmark.circle.fill") }.iconControl("Clear search")
            }
        }.padding(10).background(FlightDeck.field, in: RoundedRectangle(cornerRadius: 9))
            .padding(.horizontal, 22)
    }

    private var catalog: some View {
        let result = index.results(location)
        let rows = result.rows
        return VStack(spacing: 12) {
            if let scope {
                let base = scope.group
                let members = scope.members
                BaseControls(group: base, location: location, available: scope.available, visible: result.visible,
                             backup: { backup(base) }, rename: { naming = base }, remove: { deleting = true })
                if !location.adding {
                    let problems = scope.tree.issues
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
            if result.invalid {
                Text("Check your filters. Use a unique page name or ID for parent and under.")
                    .foregroundStyle(FlightDeck.warning)
            } else if rows.isEmpty && discovering && base == nil {
                ProgressView("Finding chat items…").frame(maxHeight: .infinity)
            } else if rows.isEmpty {
                ContentUnavailableView(location.adding ? "No more saved items" : "No items here",
                    systemImage: "books.vertical",
                    description: Text(location.adding ? "Save a copy in Library first, or clear your filters." :
                        "Create a note, save a reply or change your filters."))
            } else {
                LibraryRows(rows: rows, scope: scope, grid: grid, origins: origins, staged: Set(order),
                            stamp: result.id, open: { item in
                                location.documentBase = pageScope(item)?.group.id
                                location.document = item.id
                            }, membership: { membership($0, in: $1, include: location.adding) }, state: location)
            }
            Hairline()
            HStack {
                Text(rows.count == 1 ? "1 item" : "\(rows.count) items")
                if incomplete { Text("Some pages or chat items could not be loaded").foregroundStyle(FlightDeck.warning) }
                Spacer()
                if location.filters.filter != nil || location.filters.kind != nil || location.filters.project != nil || location.filters.savedOnly
                    || !location.filters.tags.isEmpty || location.filters.status != nil || location.filters.under != nil {
                    Button("Reset filters") { location.clearFilters() }.buttonStyle(ControlStyle())
                }
                if !location.selection.isEmpty {
                    Button("Clear selection") { location.selection = [] }
                }
                Button { revision = UUID() } label: { Image(systemName: "arrow.clockwise") }
                    .iconControl("Refresh Library").disabled(loading || discovering)
            }.font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                .padding(.horizontal, 22).padding(.bottom, 12)
        }.padding(.top, base == nil ? 16 : 0)
    }

    private var filters: some View {
        HStack(spacing: 10) {
            Picker("Project", selection: $location.filters.project) {
                Text("All projects").tag(String?.none)
                ForEach(index.projects, id: \.self) { Text($0).tag(Optional($0)) }
            }.labelsHidden().frame(maxWidth: 165)
            Picker("Type", selection: $location.filters.kind) {
                Text("All types").tag(LibraryItem.Kind?.none)
                ForEach(LibraryItem.Kind.allCases, id: \.self) { Text($0.rawValue).tag(Optional($0)) }
            }.labelsHidden().frame(maxWidth: 125)
            if let scope, !location.adding { PageFilters(location: location, members: scope.members) }
            if location.base == nil {
                Picker("Knowledge base", selection: Binding(get: { location.filters.filter }, set: location.selectBase)) {
                    Text("All bases").tag(UUID?.none)
                    ForEach(groups) { Text($0.name).tag(Optional($0.id)) }
                }.labelsHidden().frame(maxWidth: 150)
            }
            Spacer()
            Menu {
                if base == nil { Toggle("Saved only", isOn: $location.filters.savedOnly) }
                Picker("Sort by", selection: $location.filters.sort) {
                    ForEach(LibrarySort.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                }
                Button("Reset filters") { location.clearFilters() }
            } label: { Label(location.filters.savedOnly ? "Saved" : location.filters.sort.rawValue, systemImage: "arrow.up.arrow.down") }
                .fixedSize()
            Button { grid.toggle() } label: { Image(systemName: grid ? "list.bullet" : "square.grid.2x2") }
                .iconControl(grid ? "List view" : "Grid view")
        }.padding(.horizontal, 22)
    }

    private func pageNavigation(_ item: LibraryItem) -> PageNavigation? {
        guard let context = pageScope(item), let page = item.page else { return nil }
        return PageNavigation(tree: context.tree, item: item, page: page, base: context.group, follow: location.follow,
                              create: { create(parent: page.id, destination: context.group) }, properties: { properties = item },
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
                          if let target = pageScope(item)?.tree.pages[id] { location.follow(target) }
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
        let destination = base
        let connection = model.connectionKey
        let page = location.page
        importing = true
        Task {
            defer { importing = false }
            do {
                let file = try await Task.detached { try FileSnapshot.read(url, imagesAllowed: true) }.value
                guard connection == model.connectionKey, model.showingLibrary,
                      location.page == page, location.document == nil, editing == nil,
                      base == destination else { return }
                let copy = try model.libraryStore().importFile(file)
                remember(copy)
                if let destination { membership(copy, in: destination, include: true) }
            } catch { failure = error.localizedDescription }
        }
    }

    private func create(parent: UUID? = nil, destination: KnowledgeCollection? = nil) {
        do {
            var note = LibraryItem.note("Untitled")
            note.page = PageProperties(parent: parent)
            let item = try model.libraryStore().save(note, image: nil)
            if parent != nil { location.follow(item) }
            remember(item)
            if let group = destination ?? base {
                membership(item, in: group, include: true)
            }
            edit(item)
        } catch { failure = error.localizedDescription }
    }

    private func remember(_ item: LibraryItem) {
        let saved = [item] + index.saved.filter { $0.id != item.id }
        index = LibraryCatalog(saved: saved, linked: linked, groups: groups)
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
        index = LibraryCatalog(saved: index.saved, linked: linked, groups: next)
        model.refreshKnowledge()
    }

    private func remove(_ item: LibraryItem) {
        do {
            let store = try model.libraryStore()
            try store.delete(item)
            let saved = index.saved.filter { $0.id != item.id }
            location.back()
            location.selection.remove(item.digest)
            staged[item.id] = nil
            order.removeAll { $0 == item.id }
            model.refreshKnowledge()
            index = LibraryCatalog(saved: saved, linked: linked, groups: try store.collections())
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
        do {
            let store = try model.libraryStore()
            let (catalog, entries) = try await Task.detached { try (store.collections(), store.entries()) }.value
            guard !Task.isCancelled else { return }
            index = LibraryCatalog(saved: entries.items, linked: linked, groups: catalog)
            if let filter = location.filters.filter, index.scope(filter) == nil { location.selectBase(nil) }
            if let scope { location.selection.formIntersection(scope.available) }
            loaded = true
            incomplete = entries.incomplete
            let sources = model.libraryOrigins()
            origins = Dictionary(sources.map { ($0.chat.reference, $0.chat) }, uniquingKeysWith: { first, _ in first })
            if location.page == .all && !discovering { discovering = true }
            if let chat = model.activeChat, !model.enabledCollections(in: chat).isEmpty || !model.connectedNotes(in: chat).isEmpty {
                model.refreshKnowledge()
            }
        } catch { failure = error.localizedDescription }
    }

    private func discoverLinked() async {
        var items = [LibraryItem]()
        var published = 0
        var next = ContinuousClock.now
        for source in model.libraryOrigins() {
            if Task.isCancelled { return }
            do {
                items += try await model.libraryItems(source)
                guard !Task.isCancelled else { return }
                if !discovered, items.count > published, ContinuousClock.now >= next {
                    linked = items
                    index = LibraryCatalog(saved: index.saved, linked: items, groups: groups)
                    published = items.count
                    next = .now + .milliseconds(200)
                }
            } catch { incomplete = true }
        }
        guard !Task.isCancelled else { return }
        if discovered || items.count != published {
            linked = items
            index = LibraryCatalog(saved: index.saved, linked: items, groups: groups)
        }
        discovered = true
        discovering = false
    }
}
