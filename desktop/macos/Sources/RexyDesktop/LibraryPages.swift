import SwiftUI

/// The outline always shows the current base. Filters and checkboxes belong to the catalog.
struct LibraryPages: View {
    let scope: LibraryScope
    let location: LibraryLocation
    let current: UUID?
    let open: (LibraryItem) -> Void
    let browse: () -> Void
    let create: (LibraryItem) -> Void
    let properties: (LibraryItem) -> Void
    let manage: (LibraryChange.Action, [LibraryItem]) -> Void
    let arrange: (OutlineDrag, OutlineMove) -> Bool
    @Namespace private var outlineSpace
    @State private var targets = OutlineTargets()
    @GestureState private var destination: OutlineMove?
    @State private var expanded = Set<UUID>()
    @FocusState private var focused: UUID?

    private var outline: PageOutline { scope.outline }

    var body: some View {
        VStack(spacing: 8) {
            HStack {
                Text("Pages").font(FlightDeck.TypeScale.heading)
                Text("\(outline.rows.count)").foregroundStyle(FlightDeck.muted)
                Spacer()
                Button { manage(.create, []) } label: { Image(systemName: "plus") }
                    .iconControl("New page", size: .compact)
                if !outline.branches.isEmpty {
                    let collapsed = expanded.isEmpty
                    Button { expand(collapsed ? outline.branches : []) } label: {
                        Image(systemName: collapsed ? "arrow.up.left.and.arrow.down.right" : "arrow.down.right.and.arrow.up.left")
                    }.iconControl(collapsed ? "Expand all pages" : "Collapse all pages", size: .compact)
                }
            }.padding(.horizontal, 14)
            .frame(height: 32)
            .background(destination == .parent(nil) ? FlightDeck.selection : .clear)
            .contentShape(Rectangle())
            .onGeometryChange(for: CGRect.self) { $0.frame(in: .named(outlineSpace)) } action: { targets.header = $0 }
            .help("Drop a page here to move it to the top level")
            Button(action: browse) {
                Label(current == nil ? "Results" : "Back to results", systemImage: "list.bullet")
                    .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 8).frame(height: 30)
            }
            .foregroundStyle(current == nil ? FlightDeck.text : FlightDeck.inlineCode)
            .background(current == nil ? FlightDeck.selection : .clear, in: RoundedRectangle(cornerRadius: 7))
            .padding(.horizontal, 8)
            .accessibilityAddTraits(current == nil ? .isSelected : [])
            ScrollViewReader { reader in
                let visible = outline.visible(expanding: expanded)
                let selected = visible.first { $0.id == current }?.id
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 2) {
                        ForEach(visible) { row in
                            if let item = scope.tree.pages[row.id] {
                                entry(row, item: item, visible: visible, reader: reader)
                            }
                        }
                    }.padding(.horizontal, 8).padding(.bottom, 12)
                }
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .named(outlineSpace)) } action: { targets.viewport = $0 }
                .onChange(of: ObjectIdentifier(scope), initial: true) {
                    let initial = outline.rows.count <= 40 ? outline.branches : []
                    expand((location.expandedPages[scope.group.id] ?? initial).intersection(outline.branches))
                    reveal()
                }
                .onChange(of: current) { reveal() }
                // Wait for newly expanded rows to exist before asking the lazy stack to scroll.
                .task(id: selected) {
                    guard let selected else { return }
                    await Task.yield()
                    if !Task.isCancelled { reader.scrollTo(selected) }
                }
            }
        }
        .buttonStyle(ControlStyle(size: .compact))
        .padding(.top, 14)
        .background(FlightDeck.field)
        .coordinateSpace(name: outlineSpace)
    }

    private func entry(_ row: PageOutline.Row, item: LibraryItem, visible: [PageOutline.Row],
                       reader: ScrollViewProxy) -> some View {
        let active = row.id == current
        let drag = OutlineDrag(base: scope.group.id, page: row.id, revision: item.page?.revision ?? "")
        return HStack(spacing: 0) {
            if row.hasChildren {
                let shown = expanded.contains(row.id)
                Button { toggle(row.id) } label: {
                    Image(systemName: shown ? "chevron.down" : "chevron.right")
                        .font(FlightDeck.TypeScale.caption.weight(.semibold))
                }.iconControl((shown ? "Collapse " : "Expand ") + row.label, size: .compact)
            } else {
                Color.clear.frame(width: 24, height: 1)
            }
            Button {
                focused = row.id
                open(item)
            } label: {
                HStack(spacing: 7) {
                    Image(systemName: row.issue == nil ? item.kind.symbol : "exclamationmark.triangle")
                        .foregroundStyle(row.issue != nil ? FlightDeck.warning : active ? FlightDeck.accent : FlightDeck.muted)
                    Text(verbatim: row.label).lineLimit(1).truncationMode(.middle)
                        .fontWeight(active ? .semibold : .regular)
                    Spacer(minLength: 0)
                }.padding(.trailing, 6).frame(height: 30)
            }
            .help(row.label + (row.issue.map { " · " + $0 } ?? ""))
            .accessibilityLabel("Open " + row.label)
            .accessibilityValue(row.issue ?? "")
            .accessibilityAddTraits(active ? .isSelected : [])
            .focusable()
            .focused($focused, equals: row.id)
            .onKeyPress(keys: [.leftArrow, .rightArrow, .upArrow, .downArrow, .return, .space]) { press in
                if press.modifiers.contains(.option) {
                    switch press.key {
                    case .upArrow, .downArrow:
                        let step = press.key == .upArrow ? -1 : 1
                        if outline.sibling(of: row.id, direction: step) != nil { _ = arrange(drag, .sibling(step)) }
                    case .leftArrow:
                        if let parent = outline.parents[row.id] { _ = arrange(drag, .parent(outline.parents[parent])) }
                    case .rightArrow:
                        if let parent = outline.sibling(of: row.id, direction: -1) { _ = arrange(drag, .parent(parent)) }
                    default: return .ignored
                    }
                    return .handled
                }
                guard press.modifiers.intersection([.command, .control, .option, .shift]).isEmpty else {
                    return .ignored
                }
                return navigate(press.key, from: row, visible: visible, reader: reader)
            }
        }
        .padding(.leading, CGFloat(min(row.depth, 6)) * 13)
        .background(active ? FlightDeck.selection : .clear, in: RoundedRectangle(cornerRadius: 7))
        .contentShape(Rectangle())
        .onGeometryChange(for: CGRect.self) { $0.frame(in: .named(outlineSpace)) } action: { targets.rows[row.id] = $0 }
        .onDisappear { targets.rows[row.id] = nil }
        .overlay {
            if destination == .parent(row.id) {
                RoundedRectangle(cornerRadius: 7).stroke(FlightDeck.accent).allowsHitTesting(false)
            }
        }
        .simultaneousGesture(DragGesture(minimumDistance: 6, coordinateSpace: .named(outlineSpace))
            .updating($destination) { value, state, _ in
                state = targets.target(at: value.location, moving: row.id)
            }
            .onEnded { value in
                if let target = targets.target(at: value.location, moving: row.id) { _ = arrange(drag, target) }
            }, including: item.kind == .image ? .subviews : .all)
        .contextMenu {
            Button("Open") { open(item) }
            if item.kind != .image {
                Button("Add subpage…") { create(item) }
                Button("Duplicate…") { manage(.duplicate, [item]) }
                Button("Properties") { properties(item) }
                Divider()
                if let above = outline.sibling(of: row.id, direction: -1), let parent = scope.tree.pages[above], parent.kind != .image {
                    Button("Nest under " + parent.name) { _ = arrange(drag, .parent(above)) }
                }
                if let parent = outline.parents[row.id] {
                    Button("Move out one level") { _ = arrange(drag, .parent(outline.parents[parent])) }
                }
                Button("Move to parent…") { properties(item) }
            }
            Button("Rename…") { manage(.rename, [item]) }
            Button("Move up") { _ = arrange(drag, .sibling(-1)) }
                .disabled(outline.sibling(of: row.id, direction: -1) == nil)
            Button("Move down") { _ = arrange(drag, .sibling(1)) }
                .disabled(outline.sibling(of: row.id, direction: 1) == nil)
        }
    }

    private func expand(_ ids: Set<UUID>) {
        expanded = ids
        location.expandedPages[scope.group.id] = ids
    }

    private func toggle(_ id: UUID) {
        expand(expanded.symmetricDifference([id]))
    }

    private func reveal() {
        guard let current else { return }
        expand(expanded.union(outline.ancestors(of: current)))
    }

    private func navigate(_ key: KeyEquivalent, from row: PageOutline.Row, visible: [PageOutline.Row],
                          reader: ScrollViewProxy) -> KeyPress.Result {
        guard let index = visible.firstIndex(where: { $0.id == row.id }) else { return .ignored }
        var target: UUID?
        switch key {
        case .leftArrow:
            if expanded.contains(row.id) { toggle(row.id) }
            else { target = outline.parents[row.id] }
        case .rightArrow:
            if row.hasChildren && !expanded.contains(row.id) { toggle(row.id) }
            else if row.hasChildren { target = visible[index + 1].id }
        case .upArrow, .downArrow:
            let next = index + (key == .upArrow ? -1 : 1)
            if visible.indices.contains(next) { target = visible[next].id }
        case .return, .space:
            if let item = scope.tree.pages[row.id] { open(item) }
        default: return .ignored
        }
        if let target {
            reader.scrollTo(target)
            focused = target
        }
        return .handled
    }
}
