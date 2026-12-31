import SwiftUI

struct PageNavigation: View {
    @EnvironmentObject private var model: DesktopModel
    let tree: PageTree
    let item: LibraryItem
    let page: PageProperties
    let base: KnowledgeCollection
    let follow: (LibraryItem) -> Void
    let create: () -> Void
    let properties: () -> Void
    let edit: () -> Void
    let selecting: Bool

    var body: some View {
        let path = tree.ancestors(page.id)
        let children = tree.subpages(page.id)
        let links = tree.links(page.id)
        let backlinks = tree.backlinks(page.id)
        VStack(alignment: .leading, spacing: 4) {
            if !path.isEmpty || page.parent != nil {
                HStack(spacing: 5) {
                    if path.count > 3 {
                        Menu("…") { destinations(Array(path.dropLast(3))) }.fixedSize().accessibilityLabel("Ancestors")
                        Image(systemName: "chevron.right").imageScale(.small)
                    }
                    ForEach(path.suffix(3)) { ancestor in
                        Button(ancestor.name) { follow(ancestor) }.lineLimit(1).help(ancestor.name)
                        if ancestor.id != path.last?.id { Image(systemName: "chevron.right").imageScale(.small) }
                    }
                    if path.isEmpty {
                        Text("Parent unavailable").foregroundStyle(FlightDeck.warning)
                    }
                }
                .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.inlineCode)
            }
            HStack(spacing: 10) {
                Text(verbatim: item.name).font(FlightDeck.TypeScale.title).lineLimit(2).help(item.name)
                Spacer()
                if item.kind != .image {
                    Button("Edit", action: edit).disabled(selecting)
                    Button("Properties", action: properties)
                    Button("Add subpage", action: create)
                    askMenu
                }
            }
            if !children.isEmpty || !links.isEmpty || !backlinks.isEmpty || !page.tags.isEmpty || !page.status.isEmpty {
                HStack(spacing: 12) {
                    related("Subpages", children)
                    related("Links", links)
                    related("Backlinks", backlinks)
                    if !page.status.isEmpty { Text(verbatim: page.status).foregroundStyle(FlightDeck.inlineCode) }
                    Text(verbatim: page.tags.map { "#" + $0 }.joined(separator: "  ")).lineLimit(1)
                }.font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
            }
        }.buttonStyle(ControlStyle(size: .compact))
    }

    private var askMenu: some View {
        let single = tree.sources(page.id, descendants: false)
        let branch = tree.sources(page.id, descendants: true)
        return Menu("Ask") {
            Button("This page") { model.askKnowledgeBase(base, sources: single) }.disabled(single.isEmpty)
            if branch != single {
                Button("Page and subpages (\(branch.count))") { model.askKnowledgeBase(base, sources: branch) }
            }
        }.fixedSize().disabled(model.activeChat == nil || model.busy || model.localDraft || model.disconnected || branch.isEmpty)
    }

    @ViewBuilder
    private func related(_ label: String, _ rows: [LibraryItem]) -> some View {
        if !rows.isEmpty {
            Menu {
                destinations(rows)
            } label: {
                HStack(spacing: 4) {
                    Text("\(label) (\(rows.count))")
                    Image(systemName: "chevron.down").imageScale(.small)
                }
            }.fixedSize()
        }
    }

    @ViewBuilder
    private func destinations(_ rows: [LibraryItem]) -> some View {
        ForEach(rows) { row in Button(row.name) { follow(row) } }
    }
}

struct PagePropertiesEditor: View {
    @Environment(\.dismiss) private var dismiss
    let item: LibraryItem
    let tree: PageTree
    @State var page: PageProperties
    let save: (PageProperties) throws -> Void
    @State private var tags = ""
    @State private var error: String?

    private var candidates: [LibraryItem] {
        let invalid = tree.branch(page.id)
        return tree.pages.filter { !invalid.contains($0.key) && $0.value.kind != .image }
            .map(\.value).sorted { $0.name < $1.name }
    }

    private func parentLabel(_ row: LibraryItem, repeated: Bool) -> String {
        guard repeated, let id = row.page?.id else { return row.name }
        let path = tree.ancestors(id).map(\.name) + [row.name]
        return path.joined(separator: " / ") + " · " + id.uuidString.prefix(6)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Page properties").font(FlightDeck.TypeScale.title)
            Text(verbatim: item.name).lineLimit(1)
            let choices = candidates
            let names = Dictionary(grouping: choices, by: \.name)
            Form {
                Picker("Parent", selection: $page.parent) {
                    Text("No parent").tag(UUID?.none)
                    if let parent = page.parent, !choices.contains(where: { $0.page?.id == parent }) {
                        Text("Unavailable parent").tag(Optional(parent))
                    }
                    ForEach(choices) { row in
                        Text(verbatim: parentLabel(row, repeated: names[row.name]?.count != 1)).tag(row.page?.id)
                    }
                }
                TextField("Tags", text: $tags, prompt: Text("Separate tags with commas"))
                TextField("Status", text: $page.status, prompt: Text("Draft, published…"))
                TextField("Description", text: $page.description, axis: .vertical).lineLimit(2...4)
            }
            Text("Moving a page keeps its subpages and links. Shared pages change in every base.")
                .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
            if let error { Text(error).foregroundStyle(FlightDeck.warning) }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Save") {
                    do {
                        if tags != page.tags.joined(separator: ", ") {
                            page.tags = tags.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }
                                .filter { !$0.isEmpty }
                        }
                        try save(page)
                        dismiss()
                    } catch { self.error = error.localizedDescription }
                }.keyboardShortcut(.defaultAction)
            }
        }.frame(width: 410).padding(24).onAppear { tags = page.tags.joined(separator: ", ") }
    }
}

struct PageFilters: View {
    @ObservedObject var location: LibraryLocation
    let members: [LibraryItem]

    var body: some View {
        let tags = Set(members.flatMap { $0.page?.tags ?? [] }.map { $0.lowercased() }).union(location.filters.tags)
        let statuses = Set(members.compactMap(\.page?.status)).subtracting([""])
        let parents = Set(members.compactMap(\.page?.parent))
        let count = location.filters.tags.count + (location.filters.status == nil ? 0 : 1) + (location.filters.under == nil ? 0 : 1)
        Menu(count == 0 ? "Filter" : "Filters (\(count))") {
            Menu("All tags") {
                ForEach(tags.sorted(), id: \.self) { tag in
                    Toggle(tag, isOn: Binding(get: { location.filters.tags.contains(tag) }, set: { on in
                        if on { location.filters.tags.insert(tag) } else { location.filters.tags.remove(tag) }
                    }))
                }
            }.disabled(tags.isEmpty)
            Menu("Status") {
                Picker("Status", selection: $location.filters.status) {
                    Text("Any status").tag(String?.none)
                    ForEach(statuses.sorted(), id: \.self) { Text($0).tag(Optional($0)) }
                }.pickerStyle(.inline)
            }.disabled(statuses.isEmpty)
            Menu("Under") {
                Picker("Under", selection: $location.filters.under) {
                    Text("All pages").tag(UUID?.none)
                    ForEach(members.filter { $0.page.map { parents.contains($0.id) } == true }) { item in
                        Text(verbatim: item.name).tag(item.page?.id)
                    }
                }.pickerStyle(.inline)
            }.disabled(parents.isEmpty)
            Divider()
            Button("Reset filters") { location.clearFilters() }
        }.fixedSize()
    }
}
