import SwiftUI
import RexyClient

enum LibraryPage { case all, bases, project }
enum LibrarySort: String, CaseIterable { case recent = "Modified", created = "Created", title = "Name", size = "Text size" }

/// Keep view state for one connection. A filter never grants access to a project.
@MainActor
final class LibraryLocation: ObservableObject {
    let connection: String
    @Published var page = LibraryPage.all
    @Published var base: UUID?
    @Published var passage: LibraryPassage?
    @Published var reveal = UUID()
    @Published var document: String? {
        didSet { if document != oldValue { passage = nil } }
    }
    @Published var documentBase: UUID?
    @Published var filters = LibraryFilters()
    @Published var adding = false
    @Published var outlineVisible: Bool?
    var expandedPages = [UUID: Set<UUID>]()
    @Published var selection = Set<String>()

    // Scroll updates do not change the result set or any other workspace controls.
    var position = LibraryPosition()
    private var preparation: LibraryPreparation?
    private var opening: DesktopSpan?

    func prepareDocument(store: LibraryStore?, revision: UUID) {
        opening = DesktopTelemetry.begin(.openArtefact)
        if let store { preparation = LibraryPreparation(store: store, revision: revision) }
    }

    func takePreparation(connection: String, revision: UUID) -> LibraryPreparation? {
        defer { preparation = nil }
        guard self.connection == connection, preparation?.revision == revision else { return nil }
        return preparation
    }

    func finishOpening(cancelled: Bool = false) {
        guard let span = opening else { return }
        opening = nil
        if cancelled { span.end([.cancelled: 1]) }
        else { DispatchQueue.main.async { span.end([.cancelled: 0]) } }
    }

    var searchReturn: (previous: LibraryLocation, wasOpen: Bool)?
    private var trail = [(String, UUID?)]()
    private var history = [(LibraryPage, UUID?, LibraryFilters, LibraryPosition, Set<String>)]()

    init(connection: String = "") { self.connection = connection }

    func follow(_ item: LibraryItem) {
        if let document, document != item.id { trail.append((document, documentBase)) }
        document = item.id
    }

    func returnToResults() {
        trail = []
        document = nil
        documentBase = nil
    }

    /// A page may occur more than once in history, including in another base.
    func leaveRemovedPages(_ ids: Set<String>, from source: UUID?) {
        func removed(_ id: String, _ context: UUID?) -> Bool {
            guard ids.contains(id) else { return false }
            guard let source, let group = context ?? base ?? filters.filter else { return true }
            return group == source
        }
        trail.removeAll { removed($0.0, $0.1) }
        if let document, removed(document, documentBase) { back() }
    }

    // Going directly to Search must not publish a transient catalogue.
    var returnsToSearch: Bool {
        guard searchReturn != nil, let document else { return false }
        return trail.allSatisfy { $0 == (document, documentBase) }
    }

    func back() {
        if let document {
            while let last = trail.last, last == (document, documentBase) { trail.removeLast() }
            let previous = trail.popLast()
            self.document = previous?.0
            documentBase = previous?.1
        } else if let previous = history.popLast() {
            (page, base, filters, position, selection) = previous
            adding = false
        } else {
            open(base == nil ? .all : .bases)
        }
    }

    func clearFilters() {
        filters = LibraryFilters(sort: filters.sort)
        selection = []
        position = LibraryPosition()
    }

    func selectBase(_ id: UUID?) {
        filters.filter = id
        filters.tags = []
        filters.status = nil
        filters.under = nil
        filters.notesOnly = false
        position = LibraryPosition()
        selection = []
    }

    func visit(_ page: LibraryPage, base: UUID? = nil, adding: Bool = false) {
        history.append((self.page, self.base, filters, position, selection))
        reset(page, base: base)
        self.adding = adding
    }

    func open(_ page: LibraryPage, base: UUID? = nil) {
        searchReturn = nil
        history = []
        reset(page, base: base)
    }

    private func reset(_ page: LibraryPage, base: UUID?) {
        self.page = page
        self.base = base
        returnToResults()
        adding = false
        clearFilters()
    }
}

/// Keep session scope and catalog membership independent. Removing a member never deletes its copy.
struct BaseControls: View {
    @EnvironmentObject private var model: DesktopModel
    let group: KnowledgeCollection
    @ObservedObject var location: LibraryLocation
    let available: Set<String>
    let visible: Set<String>
    let selected: [LibraryItem]
    let add: () -> Void
    let backup: () -> Void
    let rename: () -> Void
    let remove: () -> Void

    var body: some View {
        let chosen = location.selection.intersection(visible)
        let chat = model.activeChat
        let enabled = chat.map { model.enabledCollections(in: $0).contains(group.id) } ?? false
        HStack(spacing: 12) {
            if location.adding {
                Text("Choose from Library").font(FlightDeck.TypeScale.heading)
                Spacer()
            } else {
                Picker("Content", selection: $location.filters.notesOnly) {
                    Text("All items").tag(false)
                    Text("Notes").tag(true)
                }.labelsHidden().pickerStyle(.segmented).frame(width: 162)
                Spacer()
                Menu {
                    if let chat, model.libraryDiscussion == nil {
                        Toggle("Use in this chat", isOn: Binding(get: { enabled }, set: { on in
                            var ids = model.enabledCollections(in: chat)
                            if on { ids.insert(group.id) } else { ids.remove(group.id) }
                            model.setCollections(ids, in: chat)
                        })).disabled(model.busy || (!enabled && model.selectedSources(in: chat) != nil))
                        Picker("Chat matching", selection: Binding(get: { model.usesMeanings(in: chat) },
                            set: { model.setMeanings($0, in: chat) })) {
                            Text("Keywords + meaning").tag(true)
                            Text("Keywords only").tag(false)
                        }
                        Divider()
                    }
                    Button("Back up base…", action: backup)
                    Button("Rename…", action: rename)
                    Button("Delete knowledge base…", role: .destructive, action: remove)
                } label: { Image(systemName: "ellipsis") }
                    .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                    .accessibilityLabel("Knowledge base options")
                if chosen.count < selected.count {
                    Text("Ask needs nonempty text").foregroundStyle(FlightDeck.muted)
                }
                Button(location.selection.isEmpty ? "Ask this base" : "Ask selected (\(chosen.count))") {
                    model.askKnowledgeBase(group, sources: location.selection.isEmpty ? nil : chosen)
                }.buttonStyle(.borderedProminent)
                    .help("Ask Rexy beside the Library with these sources")
                    .disabled(chat == nil || model.busy || model.localDraft || model.disconnected ||
                              (location.selection.isEmpty ? available.isEmpty : chosen.isEmpty || chosen.count != selected.count))
            }
            if location.adding {
                let copies = selected.filter { $0.saved == nil }.count
                if copies > 0 {
                    Text(copies == 1 ? "1 linked item will be copied" : "\(copies) linked items will be copied")
                        .foregroundStyle(FlightDeck.muted)
                }
                Button("Cancel") { location.back() }.keyboardShortcut(.cancelAction)
                Button(copies == 0 ? "Add (\(selected.count))" : "Save and add (\(selected.count))", action: add)
                    .buttonStyle(.borderedProminent).disabled(selected.isEmpty)
            }
        }
        .padding(.horizontal, 22).padding(.top, 14)
    }
}

struct CollectionNameEditor: View {
    @Environment(\.dismiss) private var dismiss
    @State var group: KnowledgeCollection
    let save: (KnowledgeCollection) throws -> Void
    @State private var error: String?
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Knowledge base name").font(FlightDeck.TypeScale.heading)
            TextField("Name", text: $group.name).focused($focused)
            if let error { Text(error).foregroundStyle(FlightDeck.warning) }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Save") {
                    group.name = group.name.trimmingCharacters(in: .whitespacesAndNewlines)
                    do { try save(group); dismiss() } catch { self.error = error.localizedDescription }
                }.keyboardShortcut(.defaultAction).disabled(group.name.isEmpty)
            }
        }.padding(20).frame(width: 360).background(FlightDeck.field).onAppear { focused = true }
    }
}
