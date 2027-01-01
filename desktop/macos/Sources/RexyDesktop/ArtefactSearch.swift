import SwiftUI
import RexyClient

extension DesktopModel {
    func openArtefact(_ item: LibraryItem) {
        guard !busy, !libraryEditing, showingSearch else { return }
        conversationSearch.selectedItem = item.id
        let target = LibraryLocation(connection: connectionKey)
        target.searchReturn = libraryLocation.searchReturn ?? (libraryLocation, showingLibrary)
        target.document = item.id
        target.prepareDocument(store: try? libraryStore(), revision: libraryRevision)
        libraryLocation = target
        showingLibrary = true
        leaveSearch()
    }
}

struct ArtefactFilters: Equatable, Sendable {
    enum Origin: String, CaseIterable, Sendable { case all = "All origins", saved = "Saved", linked = "Linked" }
    var kind: LibraryItem.Kind?
    var origin = Origin.all
    var project: URL?
    var activity = ConversationFilters.Activity.any
}

struct ArtefactHit: Identifiable, Sendable {
    let item: LibraryItem
    let date: Date?
    let excerpt: String
    let hasSource: Bool
    var id: String { item.id }

    static func find(_ items: [LibraryItem], origins: [String: LibraryOrigin], query: String,
                     filters: ArtefactFilters, now: Date = Date()) throws -> [Self] {
        let start = filters.activity.start(at: now)
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        var hits = [Self]()
        for item in items {
            try Task.checkCancellation()
            let source = origins[item.origin]
            let date = item.modified ?? item.saved ?? source?.activity
            if let start, (date ?? .distantPast) < start { continue }
            if let project = filters.project, source?.chat.url.path != project.path { continue }
            if let kind = filters.kind, item.kind != kind { continue }
            if filters.origin == .saved && item.saved == nil { continue }
            if filters.origin == .linked && item.saved != nil { continue }
            guard item.matches(term) else { continue }
            let excerpt = ConversationMatch(text: item.text, term: term)?.excerpt
                ?? item.text.prefix(200).split(whereSeparator: \.isWhitespace).joined(separator: " ")
            hits.append(Self(item: item, date: date, excerpt: excerpt, hasSource: source != nil))
        }
        return hits.sorted { ($0.date ?? .distantPast) > ($1.date ?? .distantPast) }
    }
}

struct ArtefactSearch: View {
    struct Sources: Equatable {
        let connection: String
        let revision: UUID
        let projects: [String: ProjectHistory]
        let recent: [URL]
        let linkRevision: UUID
    }

    // Start the disk read when the user requests Artefacts, so it overlaps
    // the UI transition. Only the matching visit can consume it.
    @MainActor
    final class SavedRead {
        let connection: String
        let revision: UUID
        let span: DesktopSpan?
        private let task: Task<(items: [LibraryItem], incomplete: Bool), Error>

        init(_ model: DesktopModel) {
            connection = model.connectionKey
            revision = model.libraryRevision
            span = DesktopTelemetry.begin(.savedSearch)
            let store = Result { try model.libraryStore() }
            task = Task.detached(priority: .userInitiated) {
                try Task.checkCancellation()
                return try store.get().entries()
            }
        }

        func cancel() {
            task.cancel()
            span?.end([.cancelled: 1])
        }

        func value() async throws -> (items: [LibraryItem], incomplete: Bool) {
            try await withTaskCancellationHandler { try await task.value } onCancel: { [task] in task.cancel() }
        }

        deinit { task.cancel() }
    }

    // Retain only complete link scans during one Search visit. Saved items
    // are always read again because an edit can replace or remove a copy.
    final class Links {
        private var entry: (sources: Sources, items: [LibraryItem])?

        func clear() { entry = nil }

        func items(for sources: Sources) -> [LibraryItem]? {
            guard let entry, entry.sources == sources else {
                clear()
                return nil
            }
            return entry.items
        }

        func store(_ items: [LibraryItem], for sources: Sources) {
            // Large histories remain searchable. Limit only what survives navigation.
            clear()
            guard items.count <= 1024 else { return }
            var remaining = 8 * 1024 * 1024
            for item in items {
                remaining -= item.text.utf8.count
                if remaining < 0 { return }
            }
            entry = (sources, items)
        }
    }

    struct Request: Equatable {
        let connection: String
        let query: String
        let filters: ArtefactFilters
        let snapshot: UUID?
    }

    // The persistent search field and the list must handle the same snapshot.
    struct Matches {
        let request: Request
        let rows: [ArtefactHit]

        @MainActor
        func visible(in location: SearchLocation, connection: String) -> [ArtefactHit] {
            guard request.connection == connection, request.query == location.query,
                  request.filters == location.artefactFilters else { return [] }
            return rows
        }

        @MainActor
        func navigate(_ key: KeyEquivalent, location: SearchLocation, model: DesktopModel) {
            let rows = visible(in: location, connection: model.connectionKey)
            guard !rows.isEmpty else { return }
            let index = rows.firstIndex { $0.id == location.selectedItem } ?? 0
            if key == .return { model.openArtefact(rows[index].item) }
            else {
                let next = index + (key == .downArrow ? 1 : -1)
                if rows.indices.contains(next) { location.selectedItem = rows[next].id }
            }
        }
    }

    @EnvironmentObject private var model: DesktopModel
    @Bindable var location: SearchLocation
    @Binding var matches: Matches?
    let links: Links
    @State private var items = [LibraryItem]()
    @State private var origins = [String: LibraryOrigin]()
    @State private var snapshot: UUID?
    @State private var discovering = true
    @State private var incomplete = false

    var body: some View {
        let sources = Sources(connection: model.connectionKey, revision: model.libraryRevision,
                              projects: model.projects, recent: model.recent, linkRevision: location.linkRevision)
        let request = Request(connection: model.connectionKey, query: location.query,
                              filters: location.artefactFilters, snapshot: snapshot)
        let visible = matches?.visible(in: location, connection: model.connectionKey) ?? []
        let loading = discovering || matches?.request != request
        VStack(spacing: 0) {
            VStack(spacing: FlightDeck.Spacing.row) {
                HStack {
                    Text(visible.count == 1 ? "1 artefact" : "\(visible.count) artefacts")
                    Spacer()
                    if loading {
                        Text(discovering ? "Checking conversations…" : "Filtering…")
                    } else if incomplete {
                        Text("Some sources unavailable").foregroundStyle(FlightDeck.warning)
                    }
                }
                .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                .padding(.top, FlightDeck.Spacing.small)
                Hairline()
            }
            .padding(.top, FlightDeck.Spacing.row)
            .frame(maxWidth: 840)
            .padding(.horizontal, FlightDeck.Spacing.section)
            if visible.isEmpty && loading {
                Spacer(minLength: 0)
            } else if visible.isEmpty {
                EmptyPane(title: incomplete ? "No matches in available sources" : "No artefacts found",
                          icon: "books.vertical", detail: "Try a different phrase or clear the filters.")
                    .frame(maxHeight: .infinity)
            } else {
                results(visible)
            }
        }
        .onDisappear {
            matches = nil
            location.cancelRestore()
        }
        .onChange(of: location.artefactFilters) {
            location.selectedItem = nil
            location.focusRequest = UUID()
        }
        .task(id: sources) { await load(sources: sources) }
        .task(id: request) { await filter(request) }
    }

    private func results(_ rows: [ArtefactHit]) -> some View {
        let selected = rows.first { $0.id == location.selectedItem }?.id ?? rows.first?.id
        return ScrollViewReader { reader in
            ScrollView {
                LazyVStack(spacing: FlightDeck.Spacing.tight) {
                    ForEach(rows) { hit in
                        row(hit, selected: selected == hit.id)
                    }
                }
                .frame(maxWidth: 840)
                .padding(.horizontal, FlightDeck.Spacing.section)
                .padding(.vertical, FlightDeck.Spacing.small)
                .frame(maxWidth: .infinity)
            }
            .measureScrolling(.searchScroll)
            .onChange(of: selected, initial: location.selectedItem != nil) {
                guard let selected else { return }
                reader.scrollTo(selected)
                location.restoredArtefact(selected)
            }
        }
    }

    private func row(_ hit: ArtefactHit, selected: Bool) -> some View {
        let item = hit.item
        return Button { model.openArtefact(item) } label: {
            HStack(alignment: .top, spacing: FlightDeck.Spacing.row) {
                Image(systemName: item.kind.symbol).foregroundStyle(FlightDeck.accent).frame(width: 20)
                VStack(alignment: .leading, spacing: FlightDeck.Spacing.compact) {
                    HStack {
                        highlighted(item.name, term: location.query).font(FlightDeck.TypeScale.heading).lineLimit(1)
                        Spacer()
                        if let date = hit.date { Text(date, format: .dateTime.month(.abbreviated).day().year()).fixedSize() }
                    }
                    if !hit.excerpt.isEmpty {
                        highlighted(hit.excerpt, term: location.query)
                            .font(FlightDeck.TypeScale.interface).lineLimit(2).multilineTextAlignment(.leading)
                    }
                    Text(verbatim: [item.saved == nil ? "Linked" : "Saved", item.project, item.conversation]
                        .joined(separator: " · ")).lineLimit(1).foregroundStyle(FlightDeck.muted)
                }
            }
            .font(FlightDeck.TypeScale.secondary)
            .padding(FlightDeck.Spacing.row)
            .background(selected ? FlightDeck.active : Color.clear, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            .contentShape(Rectangle())
        }
        .disabled(model.busy)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .contextMenu {
            if hit.hasSource {
                Button("Open source") { model.revealLibrarySource(item) }
            }
        }
    }

    private func filter(_ request: Request) async {
        guard request.snapshot != nil else { return }
        let span = DesktopTelemetry.begin(.filterSearch)
        defer { span?.end([.cancelled: Task.isCancelled ? 1 : 0]) }
        let work = Task.detached(priority: .userInitiated) { [items, origins] in
            try ArtefactHit.find(items, origins: origins, query: request.query, filters: request.filters)
        }
        let result = await withTaskCancellationHandler { try? await work.value } onCancel: { work.cancel() }
        guard !Task.isCancelled, let result else { return }
        guard snapshot == request.snapshot else { return }
        matches = Matches(request: request, rows: result)
    }

    // Resolve duplicates once per batch, outside the UI actor. Query changes
    // filter this snapshot without rebuilding the Library or repeating the merge.
    private func publish(saved: [LibraryItem], linked: [LibraryItem]) async {
        let merged = await Task.detached(priority: .userInitiated) {
            LibraryCatalog.merged(saved: saved, linked: linked)
        }.value
        guard !Task.isCancelled else { return }
        items = merged
        snapshot = UUID()
    }

    private func load(sources: Sources) async {
        discovering = true
        incomplete = false
        matches = nil
        items = []
        snapshot = nil
        let pending = location.takeSavedRead(connection: sources.connection, revision: sources.revision)
            ?? SavedRead(model)
        let read = pending.span
        guard let (chats, lookup) = try? await model.libraryHistory().index(), !Task.isCancelled else {
            read?.end([.cancelled: 1])
            return
        }
        origins = lookup
        var saved = [LibraryItem]()
        do {
            let entries = try await pending.value()
            if !Task.isCancelled {
                saved = entries.items
                incomplete = entries.incomplete
            }
        } catch { if !Task.isCancelled { incomplete = true } }
        guard !Task.isCancelled else { read?.end([.cancelled: 1]); return }
        let cached = links.items(for: sources)
        read?.end([.rows: saved.count, .cancelled: 0, .reused: cached == nil ? 0 : 1])
        if let prior = cached {
            await publish(saved: saved, linked: prior)
            guard !Task.isCancelled else { return }
            discovering = false
            return
        }
        items = saved
        snapshot = UUID()
        let linked = DesktopTelemetry.begin(.linkedSearch)
        var publishedCount = 0
        let result = await model.discoverLinks(chats) { batch in
            publishedCount = batch.count
            await publish(saved: saved, linked: batch)
        }
        linked?.end([.rows: result.items.count, .cancelled: Task.isCancelled ? 1 : 0])
        guard !Task.isCancelled else { return }
        // The last progressive batch can already contain the complete result.
        if result.items.count != publishedCount {
            await publish(saved: saved, linked: result.items)
            guard !Task.isCancelled else { return }
        }
        if !result.incomplete { links.store(result.items, for: sources) }
        incomplete = incomplete || result.incomplete
        discovering = false
    }
}
