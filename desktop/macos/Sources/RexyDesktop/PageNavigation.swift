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
        VStack(alignment: .leading, spacing: 4) {
            PagePath(tree: tree, page: page, follow: follow)
            HStack(spacing: 10) {
                Text(verbatim: item.name).font(FlightDeck.TypeScale.title).lineLimit(2).help(item.name)
                Spacer()
                if item.kind != .image {
                    Button("Edit", action: edit).disabled(selecting)
                        .foregroundStyle(FlightDeck.accent)
                    Button("Properties", action: properties).disabled(selecting)
                    Button("Add subpage", action: create)
                    askMenu
                }
            }
            PageRelations(tree: tree, page: page, metadata: true, follow: follow)
        }.buttonStyle(ControlStyle(size: .compact))
    }

    private var askMenu: some View {
        let single = tree.sources(page.id, descendants: false)
        let branch = tree.sources(page.id, descendants: true)
        return Menu("Ask") {
            Button("This page") { model.askKnowledgeBase(base, sources: single, page: item.name) }.disabled(single.isEmpty)
            if branch != single {
                Button("Page and subpages (\(branch.count))") { model.askKnowledgeBase(base, sources: branch, page: item.name) }
            }
        }.fixedSize().disabled(model.activeChat == nil || model.busy || model.localDraft || model.disconnected || branch.isEmpty)
    }
}

struct PagePath: View {
    let tree: PageTree
    let page: PageProperties
    let follow: (LibraryItem) -> Void

    var body: some View {
        let path = tree.ancestors(page.id)
        if !path.isEmpty || page.parent != nil {
            HStack(spacing: 5) {
                if path.count > 3 {
                    Menu("…") {
                        ForEach(path.dropLast(3)) { item in Button(item.name) { follow(item) } }
                    }.fixedSize().accessibilityLabel("Ancestors")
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
    }
}

struct PageRelations: View {
    @State private var graph = false
    @State private var showLinks = false
    let tree: PageTree
    let page: PageProperties
    let metadata: Bool
    let follow: (LibraryItem) -> Void

    var body: some View {
        let children = tree.subpages(page.id)
        let links = tree.links(page.id)
        let backlinks = tree.backlinks(page.id)
        HStack(spacing: 12) {
            Button { graph = true } label: { Label("Graph", systemImage: "point.3.connected.trianglepath.dotted") }
                .fixedSize()
                .help("Explore this page’s connections")
                .popover(isPresented: $graph) { PageGraph(tree: tree, start: page.id, follow: follow) }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) {
                    related("Subpages", children)
                    related("Links", links)
                    if !backlinks.isEmpty || tree.broken[page.id] != nil {
                        Button {
                            showLinks.toggle()
                        } label: {
                            Label("Backlinks (\(backlinks.count))", systemImage: tree.broken[page.id] == nil ?
                                  "arrow.turn.down.left" : "exclamationmark.triangle")
                        }
                    }
                }.fixedSize()
                if !children.isEmpty || !links.isEmpty || !backlinks.isEmpty || tree.broken[page.id] != nil {
                    Menu("Related") {
                        related("Subpages", children)
                        related("Links", links)
                        Button("Backlinks and unresolved links") { showLinks = true }
                    }.fixedSize()
                }
            }
            .popover(isPresented: $showLinks) { BacklinkList(tree: tree, page: page, follow: follow) }
            if metadata && !page.status.isEmpty { Text(verbatim: page.status).foregroundStyle(FlightDeck.inlineCode).lineLimit(1) }
            if metadata { Text(verbatim: page.tags.map { "#" + $0 }.joined(separator: "  ")).lineLimit(1) }
        }.font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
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
    let tree: PageTree?
    let shared: Bool
    @Binding var page: PageProperties
    @Binding var tags: String

    private var candidates: [LibraryItem] {
        guard let tree else { return [] }
        let invalid = tree.branch(page.id)
        return tree.pages.filter { !invalid.contains($0.key) && $0.value.kind != .image }
            .map(\.value).sorted { $0.name < $1.name }
    }

    private func parentLabel(_ row: LibraryItem, repeated: Bool) -> String {
        guard repeated, let tree, let id = row.page?.id else { return row.name }
        let path = tree.ancestors(id).map(\.name) + [row.name]
        return path.joined(separator: " / ") + " · " + id.uuidString.prefix(6)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if shared {
                Label("Changes apply in every base that shares this page.", systemImage: "square.stack")
                    .foregroundStyle(FlightDeck.muted)
            }
            Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 8) {
                if tree != nil || page.parent != nil {
                    GridRow {
                        Text("Parent").foregroundStyle(FlightDeck.muted)
                        let choices = candidates
                        let names = Dictionary(grouping: choices, by: \.name)
                        Picker("Parent", selection: $page.parent) {
                            Text("No parent").tag(UUID?.none)
                            if let parent = page.parent, !choices.contains(where: { $0.page?.id == parent }) {
                                Text("Unavailable parent").tag(Optional(parent))
                            }
                            ForEach(choices) { row in
                                Text(verbatim: parentLabel(row, repeated: names[row.name]?.count != 1)).tag(row.page?.id)
                            }
                        }.labelsHidden().pickerStyle(.menu).buttonStyle(.borderless)
                            .fixedSize(horizontal: false, vertical: true)
                            .frame(maxWidth: 280, alignment: .leading)
                    }
                }
                GridRow {
                    Text("Tags").foregroundStyle(FlightDeck.muted)
                    TextField("Tags", text: $tags, prompt: Text("Separate tags with commas"))
                }
                GridRow {
                    Text("Status").foregroundStyle(FlightDeck.muted)
                    TextField("Status", text: $page.status, prompt: Text("Draft, published…"))
                }
                GridRow {
                    Text("Description").foregroundStyle(FlightDeck.muted)
                    TextField("Description", text: $page.description, axis: .vertical).lineLimit(1...3)
                }
            }
            .textFieldStyle(.plain)
        }
        .font(FlightDeck.TypeScale.interface)
        .padding(14)
        .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: 8))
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
        Menu {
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
        } label: {
            filterLabel(count == 0 ? "Filter" : "Filters (\(count))",
                        icon: "line.3.horizontal.decrease", active: count > 0)
        }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
    }
}
