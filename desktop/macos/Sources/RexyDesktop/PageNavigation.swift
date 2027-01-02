import SwiftUI

struct PageNavigation: View {
    @EnvironmentObject private var model: DesktopModel
    let tree: PageTree
    let item: LibraryItem
    let page: PageProperties
    let base: KnowledgeCollection
    let place: PagePlace
    let follow: (LibraryItem) -> Void
    let create: () -> Void
    let properties: () -> Void
    let edit: () -> Void
    let selecting: Bool

    var path: some View {
        PagePath(tree: tree, page: page, follow: follow)
    }

    var relations: some View {
        PageRelations(tree: tree, page: page, metadata: true, follow: follow,
                      source: item.kind == .document ? item.text : nil,
                      position: { place.offset }, jump: place.jump)
    }

    var body: some View {
        if item.kind != .image {
            Button(action: edit) { PageTool("Edit", "pencil", active: true) }
                .disabled(selecting)
            ViewThatFits(in: .horizontal) {
                secondaryActions(compact: false)
                secondaryActions(compact: true)
            }
            Divider().frame(height: 16)
            askMenu
        }
    }

    private func secondaryActions(compact: Bool) -> some View {
        HStack(spacing: FlightDeck.Spacing.tight) {
            Button(action: properties) {
                PageTool("Properties", "slider.horizontal.3", compact: compact)
            }
            .help("Page properties")
            .disabled(selecting)
            Button(action: create) {
                PageTool("Add subpage", "doc.badge.plus", compact: compact)
            }
            .help("Add subpage")
        }.fixedSize()
    }

    private var askMenu: some View {
        let single = tree.sources(page.id, descendants: false)
        let branch = tree.sources(page.id, descendants: true)
        return Menu {
            Button("This page") { model.askKnowledgeBase(base, sources: single, page: item.name) }.disabled(single.isEmpty)
            if branch != single {
                Button("Page and subpages (\(branch.count))") { model.askKnowledgeBase(base, sources: branch, page: item.name) }
            }
        } label: {
            PageTool("Ask", "bubble.left", menu: true)
        }
        .accessibilityLabel("Ask")
        .help("Ask Rexy about this page or its subpages")
        .fixedSize().disabled(model.activeChat == nil || model.busy || model.localDraft || model.disconnected || branch.isEmpty)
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
    let source: String?
    let position: () -> Int
    let jump: (Int) -> Void

    var body: some View {
        let children = tree.subpages(page.id)
        let links = tree.links(page.id)
        let backlinks = tree.backlinks(page.id)
        HStack(spacing: 12) {
            if let source {
                PageSections(source: source, position: position, jump: jump)
            }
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
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .modifier(PropertyField())
                    }
                }
                GridRow {
                    Text("Tags").foregroundStyle(FlightDeck.muted)
                    TextField("Tags", text: $tags, prompt: Text("Separate tags with commas"))
                        .accessibilityLabel("Tags")
                        .modifier(PropertyField())
                }
                GridRow {
                    Text("Status").foregroundStyle(FlightDeck.muted)
                    TextField("Status", text: $page.status, prompt: Text("Draft, published…"))
                        .accessibilityLabel("Status")
                        .modifier(PropertyField())
                }
                GridRow {
                    Text("Description").foregroundStyle(FlightDeck.muted)
                    TextField("Description", text: $page.description, prompt: Text("Brief summary"), axis: .vertical).lineLimit(1...3)
                        .accessibilityLabel("Description")
                        .modifier(PropertyField())
                }
            }
            .textFieldStyle(.plain)
        }
        .font(FlightDeck.TypeScale.interface)
        .padding(14)
        .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: 8))
    }
}

private struct PropertyField: ViewModifier {
    func body(content: Content) -> some View {
        content
            .padding(.horizontal, FlightDeck.Spacing.small)
            .padding(.vertical, FlightDeck.Spacing.compact)
            .frame(minHeight: FlightDeck.Control.regular, alignment: .leading)
            .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
    }
}
