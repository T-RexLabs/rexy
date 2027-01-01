import SwiftUI
import RexyClient

extension DesktopModel {
    func openArtefact(_ item: LibraryItem) {
        guard !busy, !libraryEditing, showingSearch else { return }
        conversationSearch.selectedItem = item.id
        let target = LibraryLocation(connection: connectionKey)
        target.searchReturn = libraryLocation.searchReturn ?? (libraryLocation, showingLibrary)
        target.document = item.id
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
    private struct Sources: Equatable {
        let revision: UUID
        let projects: [String: ProjectHistory]
        let recent: [URL]
    }
    private struct Request: Equatable {
        let query: String
        let filters: ArtefactFilters
        let snapshot: UUID?
    }

    @EnvironmentObject private var model: DesktopModel
    @Bindable var location: SearchLocation
    @State private var items = [LibraryItem]()
    @State private var origins = [String: LibraryOrigin]()
    @State private var snapshot: UUID?
    @State private var hits = [ArtefactHit]()
    @State private var applied: Request?
    @State private var discovering = true
    @State private var incomplete = false

    var body: some View {
        let sources = Sources(revision: model.libraryRevision, projects: model.projects, recent: model.recent)
        let request = Request(query: location.query, filters: location.artefactFilters, snapshot: snapshot)
        let current = applied?.query == request.query && applied?.filters == request.filters
        let visible = current ? hits : []
        let loading = discovering || applied != request
        VStack(spacing: 0) {
            VStack(spacing: FlightDeck.Spacing.row) {
                SearchInput(location: location) { navigate($0, in: visible) }
                filterBar
                HStack {
                    Text(visible.count == 1 ? "1 artefact" : "\(visible.count) artefacts")
                    Spacer()
                    if loading {
                        ProgressView().controlSize(.small)
                        Text(discovering ? "Checking conversations…" : "Filtering…")
                    } else if incomplete {
                        Text("Some sources unavailable").foregroundStyle(FlightDeck.warning)
                    }
                }
                .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                .padding(.top, FlightDeck.Spacing.small)
                Hairline()
            }
            .padding(.top, FlightDeck.Spacing.section)
            .frame(maxWidth: 840)
            .padding(.horizontal, FlightDeck.Spacing.section)
            if visible.isEmpty && !loading {
                EmptyPane(title: incomplete ? "No matches in available sources" : "No artefacts found",
                          icon: "books.vertical", detail: "Try a different phrase or clear the filters.")
                    .frame(maxHeight: .infinity)
            } else {
                results(visible)
            }
        }
        .onChange(of: location.artefactFilters) {
            location.selectedItem = nil
            location.focusRequest = UUID()
        }
        .task(id: sources) { await load(model.libraryOrigins()) }
        .task(id: request) { await filter(request) }
    }

    private var filterBar: some View {
        SearchFilterLayout {
            HStack(spacing: FlightDeck.Spacing.small) {
                filterMenu("Project", icon: "folder", value: $location.artefactFilters.project,
                           options: [nil] + model.sortedProjects.map(Optional.some)) { url in
                    url.map { model.isChats($0) ? "No project" : model.projectLabel($0) } ?? "All projects"
                }.frame(maxWidth: 196, alignment: .leading)
                filterMenu("Type", icon: "doc", value: $location.artefactFilters.kind,
                           options: [nil] + LibraryItem.Kind.allCases.map(Optional.some)) { $0?.rawValue ?? "All types" }
            }
            HStack(spacing: FlightDeck.Spacing.small) {
                filterMenu("Origin", icon: "link", value: $location.artefactFilters.origin,
                           options: ArtefactFilters.Origin.allCases) { $0.rawValue }
                filterMenu("Last activity", icon: "calendar", value: $location.artefactFilters.activity,
                           options: ConversationFilters.Activity.allCases) { $0.rawValue }
                if location.artefactFilters != ArtefactFilters() {
                    Button("Reset") { location.artefactFilters = ArtefactFilters() }
                        .foregroundStyle(FlightDeck.accent)
                        .keyboardAction { location.artefactFilters = ArtefactFilters() }
                }
            }
        }
        .font(FlightDeck.TypeScale.secondary)
    }

    private func navigate(_ key: KeyEquivalent, in rows: [ArtefactHit]) {
        guard !rows.isEmpty else { return }
        let index = rows.firstIndex { $0.id == location.selectedItem } ?? 0
        if key == .return { model.openArtefact(rows[index].item) }
        else {
            let next = index + (key == .downArrow ? 1 : -1)
            if rows.indices.contains(next) { location.selectedItem = rows[next].id }
        }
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
            .onChange(of: selected) { if let selected { reader.scrollTo(selected) } }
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
        hits = result
        applied = request
    }

    private func load(_ chats: [LibraryOrigin]) async {
        discovering = true
        incomplete = false
        hits = []
        items = []
        applied = nil
        snapshot = nil
        let read = DesktopTelemetry.begin(.savedSearch)
        let lookup = await Task.detached {
            Dictionary(chats.map { ($0.chat.reference, $0) }, uniquingKeysWith: { first, _ in first })
        }.value
        guard !Task.isCancelled else { read?.end([.cancelled: 1]); return }
        origins = lookup
        var saved = [LibraryItem]()
        do {
            let store = try model.libraryStore()
            let entries = try await Task.detached { try store.entries() }.value
            if !Task.isCancelled {
                saved = entries.items
                incomplete = entries.incomplete
            }
        } catch { if !Task.isCancelled { incomplete = true } }
        read?.end([.rows: saved.count, .cancelled: Task.isCancelled ? 1 : 0])
        guard !Task.isCancelled else { return }
        items = saved
        snapshot = UUID()
        let linked = DesktopTelemetry.begin(.linkedSearch)
        let result = await model.discoverLinks(chats) { batch in
            items = LibraryCatalog(saved: saved, linked: batch).items
            snapshot = UUID()
        }
        linked?.end([.rows: result.items.count, .cancelled: Task.isCancelled ? 1 : 0])
        guard !Task.isCancelled else { return }
        if !result.items.isEmpty {
            items = LibraryCatalog(saved: saved, linked: result.items).items
            snapshot = UUID()
        }
        incomplete = incomplete || result.incomplete
        discovering = false
    }
}
