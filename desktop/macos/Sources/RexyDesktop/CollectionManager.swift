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
    @Published var document: String?
    private var trail = [String]()
    func follow(_ item: LibraryItem) {
        if let document, document != item.id { trail.append(document) }
        document = item.id
    }

    func back() { document = trail.popLast() }

    @Published var anchor: String?
    @Published var query = ""
    @Published var project: String?
    @Published var kind: LibraryItem.Kind?
    @Published var filter: UUID?
    @Published var tags = Set<String>()
    @Published var under: UUID?
    @Published var status: String?
    @Published var savedOnly = false
    @Published var sort = LibrarySort.recent
    @Published var adding = false
    @Published var notesOnly = false
    @Published var selection = Set<String>()

    init(connection: String = "") { self.connection = connection }

    func clearFilters() {
        tags = []
        status = nil
        under = nil
        query = ""
        project = nil
        kind = nil
        filter = nil
        savedOnly = false
    }

    func open(_ page: LibraryPage, base: UUID? = nil) {
        self.page = page
        self.base = base
        trail = []
        document = nil
        anchor = nil
        adding = false
        notesOnly = false
        selection = []
        clearFilters()
    }

    func results(_ items: [LibraryItem], groups: [KnowledgeCollection], tree: PageTree? = nil) -> [LibraryItem] {
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let group = groups.first { $0.id == (base ?? filter) }
        if let group, !adding {
            // Copy references are local shortcuts. Do not expose private locators to model filters.
            let reference = term.hasPrefix("rexy-item#")
            let members = items.filter { group.contains($0) && (!reference || $0.matches(term)) }
            let scope = tree ?? PageTree(items.filter { group.contains($0) })
            guard let query = try? PageQuery.parse(reference ? "" : term, tree: scope, tags: tags, status: status, under: under),
                  let rows = try? query.apply(members, tree: scope, sort: sort == .title ? "title" : "updated")
            else { return [] }
            let visible = rows.filter { item in
                (!notesOnly || item.isNote) && (!savedOnly || item.saved != nil)
                    && (project == nil || project == item.project) && (kind == nil || kind == item.kind)
            }
            switch sort {
            case .size: return visible.sorted { $0.text.utf8.count > $1.text.utf8.count }
            case .created: return visible.sorted { ($0.saved ?? .distantPast) > ($1.saved ?? .distantPast) }
            default: return visible
            }
        }
        let rows = items.filter { item in
            if base != nil || filter != nil {
                guard let group else { return false }
                if adding {
                    guard item.saved != nil && !group.contains(item) else { return false }
                } else if !group.contains(item) { return false }
            }
            if let status, item.page?.status.lowercased() != status.lowercased() { return false }
            if !tags.isEmpty, !tags.isSubset(of: Set(item.page?.tags.map { $0.lowercased() } ?? [])) { return false }
            return (!notesOnly || item.isNote) && (!savedOnly || item.saved != nil)
                && (project == nil || project == item.project) && (kind == nil || kind == item.kind)
                && item.matches(term)
        }
        switch sort {
        case .title: return rows.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        case .size: return rows.sorted { $0.text.utf8.count > $1.text.utf8.count }
        case .created: return rows.sorted { ($0.saved ?? .distantPast) > ($1.saved ?? .distantPast) }
        case .recent: return rows.sorted {
            ($0.modified ?? $0.saved ?? .distantPast) > ($1.modified ?? $1.saved ?? .distantPast)
        }
        }
    }
}

/// Keep session scope and catalog membership independent. Removing a member never deletes its copy.
struct BaseControls: View {
    @EnvironmentObject private var model: DesktopModel
    let group: KnowledgeCollection
    @ObservedObject var location: LibraryLocation
    let available: Set<String>
    let backup: () -> Void
    let rename: () -> Void
    let remove: () -> Void

    var body: some View {
        let chosen = location.selection.intersection(available)
        let chat = model.activeChat
        let enabled = chat.map { model.enabledCollections(in: $0).contains(group.id) } ?? false
        HStack(spacing: 12) {
            if location.adding {
                Text("Choose saved Library items").font(FlightDeck.TypeScale.heading)
                Spacer()
            } else {
                Picker("Content", selection: $location.notesOnly) {
                    Text("Sources").tag(false)
                    Text("Notes").tag(true)
                }.labelsHidden().pickerStyle(.segmented).frame(width: 162)
                Button("Add sources") {
                    location.clearFilters()
                    location.notesOnly = false
                    location.selection = []
                    location.adding = true
                }
                .buttonStyle(ControlStyle())
                Spacer()
                Menu {
                    if let chat {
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
                Button(location.selection.isEmpty ? "Ask this base" : "Ask selected (\(chosen.count))") {
                    model.askKnowledgeBase(group, sources: location.selection.isEmpty ? nil : chosen)
                }.buttonStyle(.borderedProminent)
                    .help("Start a new chat with matching text from these sources")
                    .disabled(chat == nil || model.busy || model.localDraft || model.disconnected ||
                              (location.selection.isEmpty ? available.isEmpty : chosen.isEmpty))
            }
            if location.adding {
                Button("Done") {
                    location.adding = false
                    location.clearFilters()
                }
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
