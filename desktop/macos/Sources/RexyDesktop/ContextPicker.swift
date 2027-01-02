import SwiftUI
import RexyClient

/// The composer picker owns a temporary selection. Searching or closing it never edits a draft.
struct ContextPicker: View {
    private enum Scope: String, CaseIterable {
        case all = "All", library = "Library", files = "Project files", notes = "Project notes", selected = "Selected"
    }

    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    @FocusState private var focused: Bool
    @State private var query = ""
    @State private var scope = Scope.all
    @State private var selection: String?
    @State private var batch = [ContextCopy]()
    @State private var preview: ContextCopy?
    @State private var issue: String?
    @State private var previewError: String?
    @State private var destination: SidebarChat?
    @State private var workspace: Workspace?
    @State private var project: URL?
    @State private var applying = false
    @State private var unavailable: ContextSource?
    @State private var refresh = 0
    @State private var pathOnly = true
    @State private var origins = [String: SidebarChat]()
    @State private var saved = [LibraryItem]()
    @State private var linked = [LibraryItem]()
    @State private var libraryRows = [ContextSource]()
    @State private var loading = true
    @State private var partial = false
    @State private var kind: LibraryItem.Kind?
    @State private var libraryProject: String?
    @State private var savedOnly = false
    @State private var alphabetical = false
    @State private var revision = 0
    @State private var saving: LibraryItem?
    @AppStorage("desktop.libraryGrid") private var grid = false
    @State private var index: ProjectFileIndex?
    @State private var files = [ContextSource]()
    @State private var notes = [ContextSource]()
    @State private var notesIssue: String?
    @State private var filesIssue: String?
    @State private var looking = false

    private var reader: ProjectNotes? {
        guard project != nil, let destination, model.activeChat == destination,
              workspace === model.workspace, DesktopCommand.projectNotes.info(model).enabled else { return nil }
        return workspace?.projectNotes(in: destination.id)
    }

    private var results: [ContextSource] {
        switch scope {
        case .selected: return batch.map(\.source)
        case .library: return libraryRows
        case .files: return files
        case .notes: return notes
        case .all: return libraryRows + files + notes
        }
    }

    private var current: ContextSource? {
        let rows = results
        return rows.first { $0.id == selection } ?? rows.first
    }

    private var pending: [ContextCopy] {
        if !batch.isEmpty { return batch }
        guard let preview, preview.id == current?.id else { return [] }
        return [preview]
    }

    private var imageIssue: String? {
        let images = model.annotations.compactMap(\.image) + pending.compactMap { $0.file.fixed?.image }
        guard !images.isEmpty else { return nil }
        guard model.canSendImages else { return "Choose an image-capable model first." }
        do { try Prompt.validateImages(images) }
        catch { return error.localizedDescription }
        return nil
    }

    private var bytes: Int {
        model.message(with: model.includingFiles(pending.map(\.file))).utf8.count
    }

    var body: some View {
        VStack(spacing: 0) {
            SearchField(prompt: project == nil ? "Search Library" : "Find attachments", icon: "magnifyingglass",
                        query: $query, focused: $focused, navigate: navigate)
            filters
            Hairline()
            if let current {
                HStack(spacing: 0) {
                    browser(results, current: current)
                    Rectangle().fill(FlightDeck.rule).frame(width: 1)
                    detail(current)
                }
            } else if (loading && (scope == .library || scope == .all)) || looking {
                ProgressView("Finding attachments…").frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                EmptyPane(title: "No matching items", icon: "magnifyingglass",
                          detail: scope == .notes ? (notesIssue ?? "Try another search in your registered collections.")
                              : "Try another search or choose a different source.").centered
            }
            Hairline()
            footer
        }
        .frame(width: min(924, (NSScreen.main?.visibleFrame.width ?? 1060) - 70),
               height: min(584, (NSScreen.main?.visibleFrame.height ?? 760) - 110))
        .foregroundStyle(FlightDeck.text).background(FlightDeck.background)
        .disabled(applying).interactiveDismissDisabled(applying)
        .sheet(item: $saving) { item in
            SaveLibraryItem(item: item, image: preview?.file.fixed?.image) { copy in
                saved.insert(copy, at: 0)
                revision += 1
                model.libraryRevision = UUID()
            }.environmentObject(model)
        }
        .task { await loadLibrary() }
        .task(id: Scan(project: project, refresh: refresh)) { await scan() }
        .task(id: lookup) { await findProjectItems() }
        .task(id: filtersKey) { await filterLibrary() }
        .task(id: current?.id) { await show(current) }
        .onChange(of: lookup.term) {
            libraryRows = []
            files = []
            notes = []
            selection = nil
            if scope == .selected { scope = project == nil ? .library : .all }
        }
        .onChange(of: scope) {
            selection = nil
            issue = nil
            focused = true
        }
        .onChange(of: model.activeChat) { if let destination, destination != model.activeChat { dismiss() } }
    }

    private var filters: some View {
        HStack(spacing: 8) {
            Picker("Source", selection: $scope) {
                if project != nil {
                    Text("All").tag(Scope.all)
                }
                Text("Library").tag(Scope.library)
                if project != nil {
                    Text("Project files").tag(Scope.files)
                    Text("Project notes").tag(Scope.notes)
                }
                if !batch.isEmpty { Text("Selected (\(batch.count))").tag(Scope.selected) }
            }.labelsHidden().pickerStyle(.segmented).fixedSize()
            if scope == .library {
                Menu {
                    Toggle("Saved only", isOn: $savedOnly)
                    Picker("Type", selection: $kind) {
                        Text("All types").tag(LibraryItem.Kind?.none)
                        ForEach(LibraryItem.Kind.allCases, id: \.self) { value in
                            Label(value.rawValue, systemImage: value.symbol).tag(Optional(value))
                        }
                    }
                    Picker("Project", selection: $libraryProject) {
                        Text("All projects").tag(String?.none)
                        ForEach(LibraryProject.choices(saved + linked)) { value in
                            Text(verbatim: value.label).tag(Optional(value.id))
                        }
                    }
                    Toggle("Sort by name", isOn: $alphabetical)
                    Button("Reset") {
                        savedOnly = false
                        kind = nil
                        libraryProject = nil
                        alphabetical = false
                    }
                } label: {
                    Label("Filters", systemImage: savedOnly || kind != nil || libraryProject != nil
                          ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease.circle")
                }.fixedSize()
            }
            Spacer()
            if loading || looking { ProgressView().controlSize(.small) }
            Text("\(results.count) results").foregroundStyle(FlightDeck.muted)
            Button { grid.toggle() } label: { Image(systemName: grid ? "list.bullet" : "square.grid.2x2") }
                .iconControl(grid ? "List view" : "Grid view")
        }.padding(.horizontal, FlightDeck.Spacing.panel).padding(.bottom, FlightDeck.Spacing.row)
    }

    private func browser(_ rows: [ContextSource], current: ContextSource) -> some View {
        ScrollViewReader { reader in
            ScrollView {
                LazyVGrid(columns: Array(repeating: GridItem(.flexible()), count: grid ? 2 : 1), spacing: 4) {
                    ForEach(rows) { item in
                        Button { selection = item.id } label: {
                            HStack(spacing: 8) {
                                if !grid { Image(systemName: item.symbol).frame(width: 20) }
                                VStack(alignment: .leading, spacing: 4) {
                                    if grid {
                                        thumbnail(item).frame(maxWidth: .infinity).frame(height: 76).clipped()
                                            .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: 6))
                                    }
                                    Text(verbatim: item.name).lineLimit(1).truncationMode(.middle)
                                    Text(verbatim: item.subtitle).lineLimit(1).truncationMode(.middle)
                                        .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                                }.frame(maxWidth: .infinity, alignment: .leading)
                                if batch.contains(where: { $0.id == item.id }) {
                                    Image(systemName: "checkmark.circle.fill").foregroundStyle(FlightDeck.accent)
                                }
                            }.padding(10).contentShape(Rectangle())
                                .background(item.id == current.id ? FlightDeck.selection : .clear,
                                            in: RoundedRectangle(cornerRadius: 8))
                        }.buttonStyle(ControlStyle()).id(item.id).help(item.subtitle)
                    }
                }.padding(8)
            }.onChange(of: current.id) { reader.scrollTo(current.id) }
        }.frame(width: grid ? 360 : 314)
    }

    @ViewBuilder private func thumbnail(_ source: ContextSource) -> some View {
        if case .library(let item) = source {
            LibraryThumbnail(item: item, origin: origins[item.origin])
        } else {
            Image(systemName: source.symbol)
        }
    }

    private func detail(_ source: ContextSource) -> some View {
        let staged = batch.contains { $0.id == source.id }
        return VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline) {
                Label(source.name, systemImage: source.symbol)
                    .font(FlightDeck.TypeScale.heading).lineLimit(2).truncationMode(.middle)
                Spacer()
                if case .file(let path) = source, !FileSnapshot.binaryExtensions.contains((path as NSString).pathExtension.lowercased()) {
                    Picker("Attach", selection: Binding(get: { pathOnly }, set: { value in
                        pathOnly = value
                        Task { await show(source, reference: value) }
                    })) {
                        Text("Path only").tag(true)
                        Text("Copy text").tag(false)
                    }.labelsHidden().pickerStyle(.segmented).fixedSize().disabled(staged)
                } else if case .library(let item) = source, item.saved == nil, preview?.id == source.id {
                    Button { saving = item } label: { Image(systemName: "bookmark") }
                        .iconControl("Save original to Library", size: .compact)
                }
            }
            Text(verbatim: source.subtitle).lineLimit(2).truncationMode(.middle)
                .foregroundStyle(FlightDeck.muted).textSelection(.enabled)
            Hairline()
            if let preview, preview.id == source.id {
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        SnapshotPreview(file: Binding(get: {
                            guard let copy = self.preview, copy.id == source.id else { return preview.file }
                            return copy.file
                        }, set: { value in
                            guard self.preview?.id == source.id else { return }
                            selection = source.id
                            self.preview?.file = value
                            if let index = batch.firstIndex(where: { $0.id == source.id }) {
                                batch[index].file = value
                            }
                            issue = nil
                        })).id(preview.file.id)
                        if let pin = preview.file.fixed, pin.file != nil {
                            Text(verbatim: pin.text).font(FlightDeck.TypeScale.code).textSelection(.enabled)
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }
                HStack {
                    Button { toggle(preview) } label: {
                        Label(staged ? "Remove from selection" : "Select", systemImage: staged ? "minus.circle" : "plus.circle")
                    }.buttonStyle(ControlStyle()).disabled(!staged && preview.file.emptyText)
                    Spacer()
                    if !batch.isEmpty && !staged {
                        Text("Select to include this item").foregroundStyle(FlightDeck.muted)
                    }
                }
            } else if let previewError {
                Text(previewError).foregroundStyle(FlightDeck.warning)
                Spacer()
            } else {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .font(FlightDeck.TypeScale.secondary)
        .padding(18).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(FlightDeck.field)
    }

    private var footer: some View {
        let size = bytes
        let over = size > 4096
        let imageError = imageIssue
        let missing = pending.contains { $0.file.emptyText }
        return HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 3) {
                Text(over ? "\(size - 4096) bytes over the limit. Shorten an excerpt or remove an item."
                     : "Message · \(size) / \(4096) bytes")
                    .foregroundStyle(over ? FlightDeck.warning : FlightDeck.text)
                if let unavailable {
                    Text(ContextUnavailable(source: unavailable).localizedDescription)
                        .lineLimit(2).truncationMode(.middle).foregroundStyle(FlightDeck.error)
                } else if let imageError {
                    Text(imageError).foregroundStyle(FlightDeck.warning)
                } else if let issue {
                    Text(issue).foregroundStyle(FlightDeck.error).lineLimit(2)
                } else if missing {
                    Text("Add text to empty excerpts or remove them.").foregroundStyle(FlightDeck.warning)
                } else if scope == .files, let filesIssue {
                    Text(filesIssue).foregroundStyle(FlightDeck.warning)
                } else if scope == .notes, let notesIssue {
                    Text(notesIssue).foregroundStyle(FlightDeck.warning)
                } else if partial && (scope == .library || scope == .all) {
                    Text("Some Library items are unavailable.").foregroundStyle(FlightDeck.warning)
                } else {
                    Text("Only shared when you send.").foregroundStyle(FlightDeck.muted)
                }
            }
            Spacer()
            if let unavailable {
                Button(batch.isEmpty ? "Refresh" : "Remove and refresh") {
                    batch.removeAll { $0.id == unavailable.id }
                    self.unavailable = nil
                    selection = nil
                    preview = nil
                    files = []
                    notes = []
                    if case .note = unavailable { scope = .notes } else { scope = .files }
                    refresh += 1
                }
            } else if !batch.isEmpty {
                Button("Clear selection") {
                    batch.removeAll()
                    issue = nil
                    if scope == .selected { scope = project == nil ? .library : .all }
                }
            }
            Button(batch.isEmpty ? "Add to draft" : "Add \(batch.count) to draft") { add(pending) }
                .buttonStyle(.borderedProminent).fixedSize()
                .disabled(pending.isEmpty || missing || over || unavailable != nil || imageError != nil
                          || destination == nil || model.busy || model.editingWebNote)
        }.font(FlightDeck.TypeScale.secondary).padding(.horizontal, 16).frame(height: 62)
    }

    private func toggle(_ copy: ContextCopy) {
        issue = nil
        if batch.isEmpty || unavailable?.id == copy.id { unavailable = nil }
        if let index = batch.firstIndex(where: { $0.id == copy.id }) {
            batch.remove(at: index)
            if batch.isEmpty && scope == .selected { scope = project == nil ? .library : .all }
            return
        }
        guard !copy.file.emptyText else { return }
        guard batch.reduce(copy.file.storageBytes, { $0 + $1.file.storageBytes }) <= 8 * FileSnapshot.textLimit else {
            issue = "Select fewer files in this batch."
            return
        }
        batch.append(copy)
    }

    private func navigate(_ key: KeyEquivalent) {
        guard let current else { return }
        let rows = results
        if key == .return {
            if let preview, preview.id == current.id { toggle(preview) }
        } else if let index = rows.firstIndex(where: { $0.id == current.id }) {
            let next = index + (key == .downArrow ? 1 : -1)
            if rows.indices.contains(next) { selection = rows[next].id }
        }
    }

    private func add(_ copies: [ContextCopy]) {
        guard let destination, !applying else { return }
        applying = true
        Task {
            defer { applying = false }
            do {
                try await model.addContext(copies, to: destination, workspace: workspace)
                dismiss()
                model.composerRequest = UUID()
            } catch let failure as ContextUnavailable {
                unavailable = failure.source
            } catch { issue = error.localizedDescription }
        }
    }

    private func show(_ source: ContextSource?, reference: Bool? = nil) async {
        guard !Task.isCancelled, current?.id == source?.id else { return }
        if batch.isEmpty { unavailable = nil }
        preview = nil
        previewError = nil
        issue = nil
        guard let source else { return }
        let span = DesktopTelemetry.begin(.contextPreview)
        defer { span?.finish(cancelled: true) }
        if let staged = batch.first(where: { $0.id == source.id }) {
            span?.end([.reused: 1])
            pathOnly = staged.file.fixed?.file != nil
            preview = staged
            return
        }
        do {
            let copy: ContextCopy
            switch source {
            case .library(let item):
                let image = try await model.libraryImage(item, origin: origins[item.origin])
                copy = try ContextCopy(source: source, file: item.snapshot(image: image))
            case .file(let path):
                guard let project else { return }
                let binary = FileSnapshot.binaryExtensions.contains((path as NSString).pathExtension.lowercased())
                pathOnly = !binary && (reference ?? true)
                copy = try await source.projectCopy(root: project, images: model.canSendImages, pathOnly: pathOnly)
                guard pathOnly == (copy.file.fixed?.file != nil) else { return }
            case .note:
                guard let reader else { throw ClientError("Reconnect to access project notes.") }
                copy = try await source.noteCopy(reader)
            }
            if !Task.isCancelled && current?.id == source.id {
                preview = copy
                span?.finish()
            }
        } catch {
            if !Task.isCancelled && current?.id == source.id {
                previewError = error.localizedDescription
                span?.finish(failed: true)
            }
        }
    }

    private struct Scan: Equatable {
        let project: URL?
        let refresh: Int
    }

    private struct Lookup: Equatable {
        let scan: Scan
        let term: String
        let scope: Scope
        let filesReady: Bool
    }

    private var lookup: Lookup {
        Lookup(scan: Scan(project: project, refresh: refresh),
               term: query.trimmingCharacters(in: .whitespacesAndNewlines), scope: scope, filesReady: index != nil)
    }

    private struct Filter: Equatable {
        let lookup: Lookup
        let savedOnly: Bool
        let kind: LibraryItem.Kind?
        let project: String?
        let alphabetical: Bool
        let revision: Int
    }

    private var filtersKey: Filter {
        Filter(lookup: lookup, savedOnly: savedOnly, kind: kind, project: libraryProject,
               alphabetical: alphabetical, revision: revision)
    }

    private func filterLibrary() async {
        let key = filtersKey
        guard scope == .all || scope == .library else { return }
        if !key.lookup.term.isEmpty { try? await Task.sleep(for: .milliseconds(90)) }
        guard !Task.isCancelled else { return }
        let span = DesktopTelemetry.begin(.contextFilter)
        let rows = await Task.detached(priority: .userInitiated) { [saved, linked] in
            var items = LibraryCatalog.merged(saved: saved, linked: linked).filter { item in
                (key.lookup.scope == .all || ((!key.savedOnly || item.saved != nil)
                    && (key.kind == nil || key.kind == item.kind)
                    && (key.project == nil || key.project == item.projectKey))) && item.matches(key.lookup.term)
            }
            if key.alphabetical && key.lookup.scope == .library {
                items.sort { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
            }
            return items.map(ContextSource.library)
        }.value
        let current = !Task.isCancelled && filtersKey == key
        if current { libraryRows = rows }
        span?.finish(cancelled: !current, rows: rows.count)
    }

    private func scan() async {
        guard let project else { return }
        let span = DesktopTelemetry.begin(.contextScan)
        defer { span?.finish(failed: true) }
        do {
            index = nil
            let result = try await ContextSource.projectFiles(project)
            span?.finish()
            try Task.checkCancellation()
            index = result
        } catch { if !Task.isCancelled { filesIssue = "Project files unavailable." } }
    }

    private func findProjectItems() async {
        files = []
        notes = []
        notesIssue = nil
        looking = false
        guard project != nil, scope != .library && scope != .selected else { return }
        looking = true
        defer { if !Task.isCancelled { looking = false } }
        let key = lookup
        do {
            if !key.term.isEmpty { try await Task.sleep(for: .milliseconds(110)) }
            let span = DesktopTelemetry.begin(.contextFind)
            defer { span?.end() }
            if scope != .notes, let index {
                let found = try await index.search(.init(key.term), recent: [])
                try Task.checkCancellation()
                files = found.rows.map { ContextSource.file($0.id) }
                filesIssue = index.partial || found.count > files.count ? "Showing a subset. Refine the file name." : nil
            }
            guard scope != .files else { return }
            guard let reader else {
                notesIssue = "Connect to the project to browse its notes."
                return
            }
            let groups = try await reader.catalog()
            try Task.checkCancellation()
            if groups.isEmpty { notesIssue = "No registered notes in this project." }
            for group in groups {
                try Task.checkCancellation()
                let result = try await reader.results(group.name, query: key.term)
                try Task.checkCancellation()
                notes += result.items.map { ContextSource.note(group.name, $0) }
                if result.nextAfter != nil || result.truncated || result.incomplete == true {
                    notesIssue = "Showing a subset. Refine your search or open Project Notes."
                }
            }
        } catch {
            if !Task.isCancelled { notesIssue = error.localizedDescription }
        }
    }

    private func loadLibrary() async {
        destination = model.activeChat
        workspace = model.workspace
        project = model.hasProject ? model.root : nil
        if project == nil { scope = .library }
        defer { loading = false }
        do {
            let history = model.libraryHistory()
            let store = try model.libraryStore()
            let sources = try await history.index()
            origins = sources.lookup.mapValues(\.chat)
            let entries = try await Task.detached { try store.entries() }.value
            saved = entries.items.map { $0.resolvingProject(in: sources.lookup) }
            partial = entries.incomplete
            revision += 1
            let found = await model.discoverLinks(sources.ordered) { items in
                linked = items
                revision += 1
            }
            linked = found.items
            partial = partial || found.incomplete
            revision += 1
        } catch { issue = error.localizedDescription }
    }
}
