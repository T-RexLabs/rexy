import SwiftUI
import RexyClient

/// Begin the same fresh read while SwiftUI is switching screens. Only the
/// destination may consume it, once, and only at the originating revision.
final class LibraryPreparation {
    typealias Snapshot = (groups: [KnowledgeCollection], entries: (items: [LibraryItem], incomplete: Bool))
    let revision: UUID
    private let read: Task<Snapshot, Error>

    init(store: LibraryStore, revision: UUID) {
        self.revision = revision
        read = Task.detached(priority: .userInitiated) {
            try Task.checkCancellation()
            return try (store.collections(), store.entries())
        }
    }

    func value() async throws -> Snapshot {
        try await withTaskCancellationHandler { try await read.value } onCancel: { [read] in read.cancel() }
    }

    deinit { read.cancel() }
}

// Short reads finish before a native progress indicator can be useful.
private struct LibraryLoading: View {
    @State private var visible = false

    var body: some View {
        ZStack {
            if visible { ProgressView("Opening Library…") }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task {
            do { try await Task.sleep(for: .milliseconds(150)) } catch { return }
            visible = true
        }
    }
}

struct LibraryWorkspace: View {
    @EnvironmentObject private var model: DesktopModel
    @ObservedObject var location: LibraryLocation
    @FocusState private var searching: Bool
    let headerHeight: CGFloat
    let inset: CGFloat
    @AppStorage("desktop.libraryCards") private var grid = false
    @State private var index = LibraryCatalog()
    @State private var linked = [LibraryItem]()
    @State private var discovering = false
    @State private var discovered = false
    @State private var origins = [String: SidebarChat]()
    @State private var editing: LibraryItem?
    @State private var expandedProperties = false
    @State private var compact = false
    @State private var showPagePicker = false
    @State private var change: LibraryChange?
    @State private var notice: String?
    @State private var naming: KnowledgeCollection?
    @State private var deleting = false
    @State private var loading = true
    @State private var loaded = false
    @State private var incomplete = false
    @State private var checkingSources = false
    @State private var storageRevision = UUID()
    @State private var storageList = StorageList.all
    @State private var retentionPreview: LibraryRetention?
    @State private var focusLink: String?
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
        if let scope, scope.group.contains(item) { return scope }
        if let selected = index.scope(location.documentBase), selected.group.contains(item) { return selected }
        return index.scope(groups.first(where: { $0.contains(item) })?.id)
    }

    private var workspace: LibraryScope? {
        guard !location.adding, location.page != .project else { return nil }
        if let document { return pageScope(document) }
        guard let scope, !scope.tree.pages.isEmpty else { return nil }
        return scope
    }

    private func showPages(_ context: LibraryScope) -> Bool {
        location.outlineVisible ?? (document != nil || !context.outline.branches.isEmpty)
    }

    private func pages(_ context: LibraryScope) -> some View {
        LibraryPages(scope: context, location: location, current: document?.page?.id, open: { item in
            showPagePicker = false
            guard item.id != location.document else { return }
            editing = nil
            location.follow(item)
            location.documentBase = context.group.id
        }, browse: {
            showPagePicker = false
            editing = nil
            location.returnToResults()
        }, create: { item in
            showPagePicker = false
            manage(.child, [item], context: context.group)
        }, properties: { item in
            showPagePicker = false
            location.follow(item)
            location.documentBase = context.group.id
            edit(item, properties: true)
        }, manage: { action, items in
            showPagePicker = false
            manage(action, items, context: context.group)
        }, arrange: { drag, move in
            guard !model.libraryEditing, !importing else { return false }
            let span = DesktopTelemetry.begin(.pageArrange)
            defer { span?.end([.failed: failure == nil ? 0 : 1]) }
            do {
                let result = try model.libraryStore().arrange(drag, move: move, in: context)
                publish(result)
                if let saved = result.saved.first, editing?.id == saved.id { editing = saved }
                if case .parent(let parent) = move, let parent {
                    location.expandedPages[context.group.id, default: []].insert(parent)
                }
                failure = nil
                return true
            } catch {
                failure = error.localizedDescription
                return false
            }
        })
        .disabled(model.libraryEditing)
    }

    @ViewBuilder private var content: some View {
        if let editing, let page = editing.page, let store = try? model.libraryStore() {
            LibraryEditor(item: editing, draft: PageDraft(editing, page: page),
                          expanded: $expandedProperties, reading: expandedProperties,
                          place: location.place, scope: pageScope(editing), shared: groups.filter { $0.contains(editing) }.count > 1,
                          store: store, focusLink: focusLink, createLink: createLink, saved: remember, follow: { target in
                self.editing = nil
                location.follow(target)
            }) {
                self.editing = nil
                model.libraryEditing = false
            }
            .id(editing.id + (editing.page?.revision ?? ""))
        } else if !loaded && loading {
            LibraryLoading()
        } else if location.page == .project {
            ProjectNotesView(requested: model.requestedNote, reply: model.noteReply)
                .onDisappear {
                    model.requestedNote = nil
                    model.noteReply = nil
                }
        } else if let document {
            detail(document)
                .onAppear { location.finishOpening() }
        } else if location.document != nil {
            if loading || discovering { LibraryLoading() }
            else { EmptyPane(title: "Item unavailable", icon: "doc.questionmark",
                             detail: "Go back to choose another item.").centered }
        } else if location.page == .storage {
            LibraryStorageView(catalog: index, revision: storageRevision, incomplete: incomplete, list: $storageList,
                               preview: $retentionPreview,
                               open: { location.follow($0) }, remove: { manage(.delete, $0) },
                               refresh: { revision = UUID() }, health: { checkingSources = true })
        } else if location.page == .bases, location.base == nil {
            bases
        } else if location.base != nil && base == nil {
            if loading { ProgressView() }
            else { EmptyPane(title: "Knowledge base unavailable", icon: "books.vertical",
                             detail: "Go back to the list of knowledge bases.").centered }
        } else {
            catalog
        }
    }

    var body: some View {
        GeometryReader { frame in
            let discussion = model.libraryDiscussion
            let visible = discussion?.hidden == false
            let width = min(480, max(400, frame.size.width * 0.36))
            let overlay = frame.size.width - width < 660
            ZStack(alignment: .trailing) {
                workspaceBody
                    .padding(.trailing, visible && !overlay ? width : 0)
                    .disabled(visible && overlay)
                    .accessibilityHidden(visible && overlay)
                if visible, let discussion {
                    if overlay {
                        Color.black.opacity(0.25).onTapGesture { model.libraryDiscussion?.hidden = true }
                    }
                    LibraryDiscussionPane(discussion: discussion, scope: index.scope(discussion.group),
                                          headerHeight: headerHeight) { item in
                        editing = nil
                        checkingSources = false
                        if location.adding || location.page == .project || (base != nil && base?.id != discussion.group) {
                            location.visit(.bases, base: discussion.group)
                        }
                        location.follow(item)
                        location.documentBase = discussion.group
                        if overlay { model.libraryDiscussion?.hidden = true }
                    }
                    .id(discussion.chat.id)
                    .frame(width: width)
                    .overlay(alignment: .leading) { Rectangle().fill(FlightDeck.line).frame(width: 1) }
                }
            }
            .onChange(of: location.reveal) {
                editing = nil
                checkingSources = false
                if overlay, visible { model.libraryDiscussion?.hidden = true }
            }
        }
    }

    private var workspaceBody: some View {
        VStack(spacing: 0) {
            if checkingSources {
                SourceHealthView(base: base) {
                    checkingSources = false
                    revision = UUID()
                } edit: { issue, item in
                    checkingSources = false
                    location.follow(item)
                    location.documentBase = base?.id
                    edit(item, properties: issue.kind == .parent || issue.kind == .cycle, link: issue.link)
                    revision = UUID()
                }.padding(.leading, inset)
            } else {
                header
                Hairline()
                HStack(spacing: 0) {
                    if let workspace, !compact, showPages(workspace) {
                        pages(workspace).frame(width: 248)
                        Divider()
                    }
                    content.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                }
            }
            if let notice, failure == nil, !location.adding, location.document == nil, location.page == .all || location.page == .storage || base != nil {
                HStack {
                    Text(verbatim: notice)
                    Spacer()
                    Button("Dismiss") { self.notice = nil }
                }.padding(12)
            }
            if let failure {
                HStack {
                    ViewThatFits(in: .vertical) {
                        Text(verbatim: failure).fixedSize(horizontal: false, vertical: true)
                        ScrollView { Text(verbatim: failure) }
                    }.frame(maxHeight: 100).foregroundStyle(FlightDeck.warning).textSelection(.enabled)
                    Button("Refresh") {
                        self.failure = nil
                        revision = UUID()
                    }
                    Spacer()
                    Button("Dismiss") { self.failure = nil }
                }.padding(12)
            }
            if !order.isEmpty && !model.libraryEditing && editing == nil {
                HStack {
                    Text("\(order.count) selected for draft")
                    Spacer()
                    Button("Clear") { order = []; staged = [:] }
                    Button("Add to draft") { attach(order.compactMap { staged[$0] }) }
                        .buttonStyle(.borderedProminent)
                }.padding(14)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .foregroundStyle(FlightDeck.text).background(FlightDeck.background)
        .disabled(importing)
        .onGeometryChange(for: Bool.self) { $0.size.width < 1020 } action: { value in
            compact = value
            showPagePicker = false
        }
        .sheet(item: $change) { request in
            LibraryChangeEditor(change: request, children: request.remainingChildren(in: index.saved), apply: apply)
        }
        .task(id: revision) { await load() }
        .onDisappear { location.finishOpening(cancelled: true) }
        .onChange(of: model.libraryRevision) { revision = UUID() }
        .onChange(of: model.libraryReceipt?.id) {
            if let editing, !model.libraryEditing, let receipt = model.libraryReceipt,
               receipt.appended, receipt.matches(editing) {
                self.editing = nil
            }
        }
        .onChange(of: location.adding) { _, adding in
            if adding && loaded && !discovered && !discovering { discovering = true }
        }
        .onChange(of: location.document) { _, value in
            if value == nil {
                editing = nil
                if location.searchReturn != nil, !model.showingSearch {
                    location.searchReturn = nil
                    revision = UUID()
                }
            }
        }
        .onChange(of: location.page) { old, page in
            checkingSources = false
            if old == .project { revision = UUID() }
            if page == .all && loaded && !discovered && !discovering { discovering = true }
        }
        .task(id: notice) {
            guard notice != nil else { return }
            do { try await Task.sleep(for: .seconds(4)) } catch { return }
            notice = nil
        }
        .task(id: discovering) {
            if discovering { await discoverLinked() }
        }
        .sheet(item: $naming) { group in
            CollectionNameEditor(group: group) { changed in
                let created = !groups.contains { $0.id == changed.id }
                try update(changed)
                if created { location.visit(.bases, base: changed.id) }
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

    private var displayedBase: KnowledgeCollection? {
        guard base != nil, let document, !location.adding else { return base }
        return pageScope(document)?.group
    }

    private var needsResultsButton: Bool {
        guard location.hasPreviousPage, document != nil else { return false }
        if location.searchReturn != nil || compact { return true }
        // The expanded Pages outline already includes Back to results.
        guard let workspace else { return true }
        return !showPages(workspace)
    }

    private func returnToResults() {
        editing = nil
        if let origin = location.searchReturn {
            model.libraryLocation = origin.previous
            model.showingLibrary = origin.wasOpen
            model.showSearch()
        } else {
            location.returnToResults()
        }
    }

    private var header: some View {
        HStack(spacing: FlightDeck.Spacing.row) {
            if !model.showsSidebar {
                PanelButton(icon: "sidebar.left", title: "Show sidebar", action: model.toggleSidebar)
            }
            if location.document != nil || location.page != .all {
                Button {
                    if location.returnsToSearch {
                        returnToResults()
                    } else {
                        editing = nil
                        location.back()
                    }
                } label: { Image(systemName: "chevron.left") }.iconControl("Back")
            }
            if location.canGoForward {
                Button {
                    editing = nil
                    location.forward()
                } label: { Image(systemName: "chevron.right") }.iconControl("Forward")
            }
            if let workspace {
                let shown = compact ? showPagePicker : showPages(workspace)
                Button {
                    if compact { showPagePicker.toggle() }
                    else { location.outlineVisible = !shown }
                } label: {
                    Label("Pages", systemImage: "list.bullet.indent")
                        .foregroundStyle(shown ? FlightDeck.accent : FlightDeck.muted)
                        .padding(.horizontal, 4)
                }
                .fixedSize()
                .accessibilityLabel(shown ? "Hide pages" : "Show pages")
                .help(shown ? "Hide pages" : "Show pages")
                .popover(isPresented: $showPagePicker, arrowEdge: .bottom) {
                    pages(workspace).frame(width: 284, height: 390)
                }
            }
            let headerBase = displayedBase
            let title = location.page == .storage ? "Library storage" : "Library"
            Text(headerBase?.name ?? (location.page == .bases && document == nil ? "Knowledge bases" : title))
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
            if importing || (loaded && loading && (location.document == nil || document != nil)) ||
                (discovering && (location.adding || (location.page == .all && base == nil && location.document == nil))) {
                ProgressView().controlSize(.small)
            }
            Spacer()
            if needsResultsButton {
                Button(action: returnToResults) {
                    Label(location.searchReturn == nil ? "Results" : "Search results",
                          systemImage: location.searchReturn == nil ? "list.bullet" : "magnifyingglass")
                }
                .fixedSize()
                .help("Return directly to the original results")
            }
            if location.page == .all && location.document == nil {
                Button("Knowledge bases") { location.visit(.bases) }
                if model.hasProject {
                    Button("Project notes") { location.visit(.project) }
                        .disabled(!DesktopCommand.projectNotes.info(model).enabled)
                }
            }
            if location.document == nil && location.page != .project && location.page != .storage && !location.adding {
                if location.page == .bases && base == nil {
                    Button("Restore base…", action: restore).disabled(!loaded || importing)
                    Button("New base") { naming = KnowledgeCollection(name: "") }.disabled(!loaded)
                } else {
                    Menu {
                        Button("New note…") { manage(.create, []) }
                        Button("Import files…", action: importSource)
                        if let base {
                            Button("From Library…") { location.visit(.bases, base: base.id, adding: true) }
                        }
                        Divider()
                        Button("New knowledge base…") { naming = KnowledgeCollection(name: "") }
                    } label: { Label("Add", systemImage: "plus") }.fixedSize().disabled(!loaded || loading)
                }
            }
            if model.libraryDiscussion?.hidden == true {
                Button(action: model.showDiscussion) {
                    Label("Show chat", systemImage: "bubble.left").foregroundStyle(FlightDeck.accent)
                }.fixedSize()
            }
            if model.libraryDiscussion?.hidden != false {
                Button { model.showingLibrary = false } label: {
                    Image(systemName: "xmark")
                }.iconControl("Return to conversation")
            }
        }
        .disabled(model.libraryEditing)
        .buttonStyle(ControlStyle())
        .padding(.leading, inset + FlightDeck.Spacing.transcript).padding(.trailing, FlightDeck.Control.panelInset)
        .frame(height: headerHeight).background(TitleDragArea())
    }

    private var bases: some View {
        VStack(spacing: FlightDeck.Spacing.row) {
            search
            let rows = groups.filter { location.filters.query.isEmpty || $0.name.localizedStandardContains(location.filters.query) }
            if rows.isEmpty {
                EmptyPane(title: groups.isEmpty ? "Create a knowledge base" : "No matching bases",
                    icon: "books.vertical",
                    detail: groups.isEmpty ? "Group notes and saved items to ask questions across conversations." :
                        "Try another name or clear the search.").centered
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
                    }.padding(.horizontal, FlightDeck.Spacing.section)
                }
            }
        }.padding(.top, 16)
    }

    private var search: some View {
        HStack {
            Image(systemName: "magnifyingglass").foregroundStyle(FlightDeck.muted)
            TextField("Search \(location.adding ? "Library" : base?.name ?? (location.page == .bases ? "knowledge bases" : "Library"))",
                      text: $location.filters.query).textFieldStyle(.plain).focused($searching)
                .help(base == nil || location.adding ? "Search Library" : "Combine tag:agents status:published and under:\"Page name\"")
            if !location.filters.query.isEmpty {
                Button {
                    location.filters.query = ""
                    searching = true
                } label: { Image(systemName: "xmark.circle.fill") }.iconControl("Clear search")
            }
        }
        .font(FlightDeck.TypeScale.interface)
        .frame(height: FlightDeck.Spacing.search)
        .padding(.horizontal, FlightDeck.Spacing.row)
        .searchSurface(focused: searching)
        .padding(.horizontal, FlightDeck.Spacing.section)
    }

    private var catalog: some View {
        let result = index.results(location)
        let rows = result.rows
        let selected = result.selected(location.selection)
        let filtered = location.filters != LibraryFilters(sort: location.filters.sort)
        return VStack(spacing: FlightDeck.Spacing.row) {
            if let scope {
                let base = scope.group
                let members = scope.members
                BaseControls(group: base, location: location, available: scope.available, visible: result.visible,
                             selected: selected, add: {
                                 apply(LibraryChange(action: .add, items: selected, source: nil, groups: groups, destination: base.id))
                             }, backup: { backup(base) }, rename: { naming = base }, remove: { deleting = true })
                if !location.adding && (!scope.tree.issues.isEmpty || members.count < base.members.count) {
                    Button { checkingSources = true } label: {
                        Label("Some sources need attention · Review", systemImage: "exclamationmark.triangle")
                    }.buttonStyle(ControlStyle()).foregroundStyle(FlightDeck.warning)
                }
            }
            search
            filters
            if !location.filters.summary.isEmpty {
                let summary = location.filters.summary.joined(separator: " · ")
                Text(verbatim: summary).font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                    .lineLimit(2).help(summary).frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, FlightDeck.Spacing.section)
            }
            if result.invalid {
                EmptyPane(title: "Check your filters", icon: "line.3.horizontal.decrease.circle",
                          detail: "Use a unique page name or ID for parent and under.").centered
            } else if rows.isEmpty && discovering && (base == nil || location.adding) {
                ProgressView("Finding chat items…").frame(maxHeight: .infinity)
            } else if rows.isEmpty, let base, base.members.isEmpty, !location.adding {
                EmptyPane(title: "This base is empty", icon: "books.vertical",
                          detail: "Add Library items, import files or start with a note.") {
                    VStack(spacing: FlightDeck.Spacing.small) {
                        Button("From Library…") { location.visit(.bases, base: base.id, adding: true) }
                        Button("Import files…", action: importSource)
                        Button("New note…") { manage(.create, []) }.buttonStyle(.borderedProminent)
                    }.disabled(loading)
                }
                .centered
            } else if rows.isEmpty && location.adding {
                EmptyPane(title: "No matching items to add", icon: "books.vertical",
                          detail: "Only items outside this base appear here.").centered
            } else if rows.isEmpty && filtered {
                EmptyPane(title: "No matching items", icon: "magnifyingglass",
                          detail: "Try a different phrase or reset the filters.").centered
            } else if rows.isEmpty {
                EmptyPane(title: "Your Library", icon: "books.vertical",
                          detail: "Create a note, import files or save a reply.").centered
            } else {
                LibraryRows(rows: rows, scope: scope, grid: grid, origins: origins, projectLabels: index.projectLabels,
                            staged: Set(order),
                            stamp: result.id, open: { item in
                                location.documentBase = pageScope(item)?.group.id
                                location.document = item.id
                            }, manage: { manage($1, [$0]) }, state: location)
            }
            Hairline()
            HStack {
                Text(rows.count == 1 ? "1 item" : "\(rows.count) items")
                if location.page == .all && location.selection.isEmpty {
                    Button {
                        storageList = .all
                        retentionPreview = nil
                        location.visit(.storage)
                    } label: {
                        Label("Manage storage", systemImage: "internaldrive")
                    }.buttonStyle(ControlStyle(size: .compact))
                }
                if !location.adding && location.selection.isEmpty {
                    Button { checkingSources = true } label: {
                        Label("Source health", systemImage: "heart.text.square")
                    }.buttonStyle(ControlStyle(size: .compact))
                }
                if incomplete && (base == nil || location.adding) {
                    Image(systemName: "exclamationmark.triangle").foregroundStyle(FlightDeck.warning)
                        .help("Some pages or chat items could not be loaded. Check Source health for saved pages.")
                }
                Spacer()
                if filtered {
                    Button("Reset filters") { location.clearFilters() }.buttonStyle(ControlStyle())
                }
                if !location.selection.isEmpty {
                    let hidden = location.selection.count - selected.count
                    Text("\(selected.count) selected" + (hidden > 0 ? " · \(hidden) hidden" : ""))
                    if !location.adding {
                        Menu("Organize") {
                            if selected.contains(where: { $0.saved == nil }) {
                                Button("Save linked items…") { manage(.save, selected.filter { $0.saved == nil }) }
                            }
                            Button("Add to base…") { manage(.add, selected) }
                            if base != nil {
                                Button("Move to base…") { manage(.move, selected) }
                                Button("Remove from base…") { manage(.remove, selected) }
                            }
                            Divider()
                            Button("Delete from Library…", role: .destructive) { manage(.delete, selected) }
                                .disabled(selected.contains { $0.saved == nil })
                        }.fixedSize().disabled(selected.isEmpty)
                    }
                    Button("Clear selection") { location.selection = [] }
                }
                Button { revision = UUID() } label: { Image(systemName: "arrow.clockwise") }
                    .iconControl("Refresh Library").disabled(loading || discovering)
            }.font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                .padding(.horizontal, FlightDeck.Spacing.section).padding(.bottom, FlightDeck.Spacing.row)
        }.padding(.top, base == nil ? 16 : 0)
    }

    private var filters: some View {
        SearchFilterLayout(trailing: true) {
            HStack(spacing: FlightDeck.Spacing.small) {
                let projects = index.projects
                let names = index.projectLabels
                filterMenu("Project", icon: "folder", value: $location.filters.project,
                           options: [nil] + projects.map { Optional($0.id) }) { choice in
                    choice.map { names[$0] ?? LibraryProject.unknown } ?? "All projects"
                }.frame(maxWidth: 154, alignment: .leading)
                    .frame(maxWidth: 165, alignment: .leading)
                filterMenu("Type", icon: "doc", value: $location.filters.kind,
                           options: [nil] + LibraryItem.Kind.allCases.map(Optional.some)) { $0?.rawValue ?? "All types" }
                if location.base == nil {
                    let names = Dictionary(uniqueKeysWithValues: groups.map { ($0.id, $0.name) })
                    filterMenu("Knowledge base", icon: "books.vertical",
                               value: Binding(get: { location.filters.filter }, set: location.selectBase),
                               options: [nil] + groups.map { Optional($0.id) }) { choice in
                        choice.flatMap { names[$0] } ?? "All bases"
                    }
                    .frame(maxWidth: 165, alignment: .leading)
                }
            }
            .fixedSize(horizontal: true, vertical: false)
            HStack(spacing: FlightDeck.Spacing.small) {
                LibraryRefinements(location: location, members: location.adding ? index.saved : scope?.members ?? index.saved)
                Menu {
                    Picker("Sort by", selection: $location.filters.sort) {
                        ForEach(LibrarySort.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                    }
                } label: {
                    filterLabel(location.filters.sort.rawValue, icon: "arrow.up.arrow.down", active: false)
                }
                .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
                .accessibilityLabel("Sort Library")
                Button { grid.toggle() } label: { Image(systemName: grid ? "list.bullet" : "square.grid.2x2") }
                    .iconControl(grid ? "List view" : "Grid view")
            }
        }
        .font(FlightDeck.TypeScale.secondary)
        .padding(.horizontal, FlightDeck.Spacing.section)
    }

    private func pageNavigation(_ item: LibraryItem) -> PageNavigation? {
        guard let context = pageScope(item), let page = item.page else { return nil }
        return PageNavigation(tree: context.tree, item: item, page: page, base: context.group, place: location.place,
                              follow: location.follow,
                              create: { manage(.child, [item], context: context.group) }, properties: { edit(item, properties: true) },
                              edit: { edit(item) }, selecting: !order.isEmpty)
    }

    private func detail(_ item: LibraryItem) -> some View {
        LibraryDetail(item: item, origin: origins[item.origin], stagedFile: staged[item.id],
                      selecting: !order.isEmpty, destination: model.activeChat, onSave: remember,
                      onDelete: { manage(.delete, [item]) }, onStage: { stage(item, file: $0) },
                      onAttach: { attach([$0]) }, leave: { model.showingLibrary = false },
                      navigation: location.adding ? nil : pageNavigation(item), edit: { edit(item) },
                      manage: { manage($0, [item], context: pageScope(item)?.group) },
                      inBase: pageScope(item) != nil, choosing: location.adding,
                      passage: location.passage, closePassage: { location.passage = nil },
                      openPage: { id in
                          if let target = pageScope(item)?.tree.pages[id] { location.follow(target) }
                          else { failure = "This page is unavailable in this base." }
                      })
            .id(item.id)
    }

    private func edit(_ item: LibraryItem, properties: Bool = false, link: String? = nil) {
        focusLink = link
        expandedProperties = properties
        editing = item
    }

    private func createLink(_ title: String) -> LibraryItem? {
        guard let document, let scope = pageScope(document) else { return nil }
        var request = LibraryChange(action: .create, items: [], source: scope.group, groups: groups)
        request.title = title
        request.destination = scope.group.id
        do {
            let result = try model.libraryStore().apply(request)
            publish(result)
            return result.saved.first
        } catch {
            failure = error.localizedDescription
            return nil
        }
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
        panel.allowsMultipleSelection = true
        panel.prompt = "Import"
        panel.message = "Save text or image copies in \(base?.name ?? "Library") without a project. Original files stay unchanged."
        guard let window = NSApp.mainWindow else { return }
        let destination = base
        let catalog = groups
        let connection = model.connectionKey
        panel.beginSheetModal(for: window) { response in
            guard response == .OK, connection == model.connectionKey else { return }
            importFiles(panel.urls, destination: destination, catalog: catalog)
        }
    }

    private func importFiles(_ urls: [URL], destination: KnowledgeCollection?, catalog: [KnowledgeCollection]) {
        perform {
            let store = try model.libraryStore()
            let connection = model.connectionKey
            let result = try await Task.detached {
                try store.importFiles(urls, into: destination, groups: catalog)
            }.value
            guard connection == model.connectionKey else { return }
            publish(result)
            let summary = "Imported \(result.saved.count) of \(urls.count) into \(destination?.name ?? "Library")."
            if let failure { self.failure = summary + "\n" + failure }
            else { notice = summary }
        }
    }

    private func manage(_ action: LibraryChange.Action, _ items: [LibraryItem], context: KnowledgeCollection? = nil) {
        if action == .edit, let item = items.first {
            location.follow(item)
            edit(item)
            return
        }
        let source = context ?? base
        var request = LibraryChange(action: action, items: items, source: source, groups: groups)
        if request.createsNote { request.destination = source?.id }
        if action == .rename { request.title = items.first?.name ?? "" }
        if action == .duplicate, let item = items.first {
            request.title = String(item.name.prefix(95)) + " copy"
        }
        change = request
    }

    private func perform(_ operation: @escaping @MainActor () async throws -> Void) {
        importing = true
        failure = nil
        notice = nil
        Task { @MainActor in
            defer { importing = false }
            do { try await operation() }
            catch { failure = error.localizedDescription }
        }
    }

    private func apply(_ request: LibraryChange) {
        perform {
            let store = try model.libraryStore()
            let connection = model.connectionKey
            var images = [String: String]()
            for item in request.linked where item.kind == .image {
                images[item.id] = try await model.libraryImage(item, origin: origins[item.origin])
            }
            guard connection == model.connectionKey else { return }
            let result = try await Task.detached { [images] in
                try store.apply(request, images: images)
            }.value
            guard connection == model.connectionKey else { return }
            publish(result, removing: request.action == .delete ? request.items : [])
            if request.action == .rename, let renamed = result.saved.first, editing?.id == renamed.id {
                editing = renamed
            }
            if request.createsNote, let note = result.saved.first {
                location.follow(note)
                location.documentBase = request.destination
                edit(note)
                return
            }
            if location.adding {
                location.back()
            } else {
                location.selection.subtract(request.items.map(\.digest))
                if [.move, .remove, .delete].contains(request.action) {
                    let source = request.action == .delete ? nil : request.source?.id
                    location.leaveRemovedPages(Set(request.items.map(\.id)), from: source)
                }
            }
            guard result.failures.isEmpty else { return }
            let count = request.items.count
            let subject = count == 1 ? "1 item" : "\(count) items"
            let target = result.groups.first { $0.id == request.destination }?.name ?? "Library"
            switch request.action {
            case .add: notice = "Added \(subject) to \(target)."
            case .save: notice = "Saved \(subject) to Library."
            case .move: notice = "Moved \(subject) to \(target)."
            case .remove: notice = "Removed \(subject) from this base. Kept in Library."
            case .delete: notice = "Deleted \(subject) from Library."
            default: break
            }
        }
    }

    private func publish(_ result: LibraryChangeResult, removing: [LibraryItem] = []) {
        storageRevision = UUID()
        let removed = Set(removing.map(\.id))
        for id in removed { staged[id] = nil }
        order.removeAll { removed.contains($0) }
        let replaced = removed.union(result.saved.map(\.id))
        let saved = result.saved + index.saved.filter { !replaced.contains($0.id) }
        index = LibraryCatalog(saved: saved, linked: linked, groups: result.groups, chats: index.chats)
        model.refreshKnowledge()
        if !result.failures.isEmpty {
            failure = result.failures.joined(separator: "\n")
            if !removed.isEmpty { revision = UUID() }
        }
    }

    private func remember(_ item: LibraryItem) {
        storageRevision = UUID()
        let saved = [item] + index.saved.filter { $0.id != item.id }
        index = LibraryCatalog(saved: saved, linked: linked, groups: groups, chats: index.chats)
        location.document = item.id
        if let chat = model.activeChat, !model.enabledCollections(in: chat).isEmpty {
            model.refreshKnowledge()
        }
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
        storageRevision = UUID()
        index = LibraryCatalog(saved: index.saved, linked: linked, groups: next, chats: index.chats)
        model.refreshKnowledge()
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
            order = []
            staged = [:]
            if model.libraryDiscussion != nil { model.showDiscussion() }
            else { model.showingLibrary = false }
        } catch { failure = error.localizedDescription }
    }

    private func load() async {
        let span = DesktopTelemetry.begin(.library)
        defer { span?.finish(cancelled: true) }
        loading = true
        incomplete = false
        defer { if !Task.isCancelled { loading = false } }
        do {
            let catalogWait = span?.child(.libraryCatalog)
            defer { catalogWait?.finish(failed: true) }
            let pending = location.takePreparation(connection: model.connectionKey, revision: model.libraryRevision)
            let preparation = try pending ?? LibraryPreparation(store: model.libraryStore(), revision: model.libraryRevision)
            let (catalog, entries) = try await preparation.value()
            catalogWait?.finish(rows: entries.items.count)
            guard !Task.isCancelled else { return }
            let originsRead = span?.child(.libraryOrigins)
            defer { originsRead?.finish(failed: true) }
            let sources = try await model.libraryHistory().index()
            originsRead?.finish(rows: sources.ordered.count)
            guard !Task.isCancelled else { return }
            // Resolve the target before publishing a catalog. Publishing a
            // saved-only catalog first lays out the wrong document state.
            if location.searchReturn != nil {
                if let id = location.document, !entries.items.contains(where: { $0.id == id }),
                   let separator = id.firstIndex(of: "/"),
                   let source = sources.lookup[String(id[..<separator])] {
                    let links = try await model.libraryItems(source)
                    guard !Task.isCancelled, location.document == id else { return }
                    linked = links
                } else {
                    linked = []
                }
            }
            let build = span?.child(.libraryIndex)
            let saved = entries.items.map { $0.resolvingProject(in: sources.lookup) }
            index = LibraryCatalog(saved: saved, linked: linked, groups: catalog, chats: Set(sources.lookup.keys))
            if let filter = location.filters.filter, index.scope(filter) == nil { location.selectBase(nil) }
            if let scope, !location.adding { location.selection.formIntersection(scope.group.members.keys) }
            storageRevision = UUID()
            loaded = true
            incomplete = entries.incomplete
            origins = sources.lookup.mapValues(\.chat)
            build?.finish(rows: saved.count + linked.count)
            if location.searchReturn != nil, location.document != nil {
                if document == nil { location.finishOpening(cancelled: true) }
            } else if (location.page == .all || location.adding) && !discovering {
                discovering = true
            }
            if let chat = model.activeChat, !model.enabledCollections(in: chat).isEmpty || !model.connectedNotes(in: chat).isEmpty {
                model.refreshKnowledge()
            }
            span?.finish()
        } catch {
            span?.finish(failed: true)
            guard !Task.isCancelled else { return }
            location.finishOpening(cancelled: true)
            failure = error.localizedDescription
        }
    }

    private func discoverLinked() async {
        var sources = model.libraryOrigins()
        if location.searchReturn != nil, let id = location.document {
            sources = sources.filter { id.hasPrefix($0.chat.reference + "/") }
        }
        let result = await model.discoverLinks(sources) { batch in
            if !discovered {
                linked = batch
                index = LibraryCatalog(saved: index.saved, linked: batch, groups: groups, chats: index.chats)
            }
        }
        guard !Task.isCancelled else { return }
        if result.incomplete { incomplete = true }
        let items = result.items
        if discovered || items.count != linked.count {
            linked = items
            index = LibraryCatalog(saved: index.saved, linked: items, groups: groups, chats: index.chats)
        }
        discovered = location.searchReturn == nil
        discovering = false
    }
}
