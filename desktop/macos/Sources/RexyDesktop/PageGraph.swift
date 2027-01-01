import SwiftUI

/// A local graph uses the same membership snapshot as page navigation.
/// Each neighbour appears once, even when it has several relationships.
struct PageNeighbour: Identifiable {
    let id: UUID
    let name: String
    var relations: [String]

    static func connections(_ tree: PageTree, around focus: UUID) -> [Self] {
        guard let page = tree.pages[focus]?.page else { return [] }
        var entries = [Self]()
        var positions = [UUID: Int]()
        func append(_ item: LibraryItem, _ relation: String) {
            guard let id = item.page?.id, id != focus else { return }
            if let index = positions[id] {
                if !entries[index].relations.contains(relation) { entries[index].relations.append(relation) }
            } else {
                positions[id] = entries.count
                entries.append(Self(id: id, name: item.name, relations: [relation]))
            }
        }
        if let parent = page.parent, let item = tree.pages[parent] { append(item, "Parent") }
        for item in tree.subpages(focus) { append(item, "Subpage") }
        for item in tree.links(focus) { append(item, "Links to") }
        for item in tree.backlinks(focus) { append(item, "Linked from") }
        return entries
    }
}

struct PageGraph: View {
    let tree: PageTree
    let start: UUID
    let follow: (LibraryItem) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var trail = [UUID]()
    @State private var neighbours = [PageNeighbour]()
    @State private var offset = 0
    @State private var query = ""
    private let batch = 6

    private var focus: UUID { trail.last ?? start }

    var body: some View {
        let matches = query.isEmpty ? neighbours : neighbours.filter { $0.name.localizedStandardContains(query) }
        let visible = Array(matches.dropFirst(offset).prefix(batch))
        VStack(spacing: 12) {
            HStack {
                Button { _ = trail.popLast() } label: { Image(systemName: "chevron.left") }
                    .iconControl("Back in graph").disabled(trail.isEmpty)
                Text("Page graph").font(FlightDeck.TypeScale.label)
                Spacer()
                TextField("Filter connections", text: $query)
                    .textFieldStyle(.roundedBorder).frame(maxWidth: 180)
                Button { dismiss() } label: { Image(systemName: "xmark") }.iconControl("Close graph")
            }
            if visible.isEmpty {
                ContentUnavailableView(query.isEmpty ? "No connections" : "No matches", systemImage: "point.3.connected.trianglepath.dotted",
                    description: Text(query.isEmpty ? "Link a page with [[ or add a subpage." : "Try another name."))
                    .frame(height: 300)
            } else {
                diagram(visible)
            }
            HStack {
                Text(matches.count == 1 ? "1 connection" : "\(matches.count) connections").foregroundStyle(FlightDeck.muted)
                if matches.count > batch {
                    Button { offset -= batch } label: { Image(systemName: "chevron.left") }
                        .iconControl("Previous connections").disabled(offset == 0)
                    Text("\(offset / batch + 1) / \((matches.count + batch - 1) / batch)")
                    Button { offset += batch } label: { Image(systemName: "chevron.right") }
                        .iconControl("Next connections").disabled(offset + batch >= matches.count)
                }
                Spacer()
                if focus == start {
                    Text("Select a page to explore").foregroundStyle(FlightDeck.muted)
                } else {
                    Button("Open page") {
                        guard let page = tree.pages[focus] else { return }
                        dismiss()
                        follow(page)
                    }.disabled(tree.pages[focus] == nil)
                }
            }
        }
        .font(FlightDeck.TypeScale.interface)
        .padding(16).frame(width: 538)
        .background(FlightDeck.field)
        .onChange(of: query) { offset = 0 }
        .onChange(of: focus, initial: true) {
            let span = DesktopTelemetry.begin(.graph)
            query = ""
            offset = 0
            neighbours = PageNeighbour.connections(tree, around: focus)
            span?.end([.rows: neighbours.count])
        }
    }

    private func diagram(_ visible: [PageNeighbour]) -> some View {
        let middle = CGPoint(x: 253, y: 150)
        let points = visible.indices.map { index in
            let angle = Double(index) * 2 * Double.pi / Double(visible.count)
            return CGPoint(x: middle.x + 178 * cos(angle), y: middle.y + 128 * sin(angle))
        }
        return ZStack(alignment: .topLeading) {
            Path { path in
                for point in points {
                    let dx = point.x - middle.x, dy = point.y - middle.y
                    let edge = max(abs(dx) / 69, abs(dy) / 27)
                    path.move(to: CGPoint(x: middle.x + dx / edge, y: middle.y + dy / edge))
                    path.addLine(to: point)
                }
            }.stroke(FlightDeck.muted.opacity(0.6), lineWidth: 1)
            Text(verbatim: tree.pages[focus]?.name ?? "Page")
                .font(FlightDeck.TypeScale.label).lineLimit(2)
                .foregroundStyle(FlightDeck.accent)
                .frame(width: 138, height: 54)
                .background(FlightDeck.active, in: RoundedRectangle(cornerRadius: 9))
                .position(middle)
            ForEach(visible.indices, id: \.self) { i in
                let node = visible[i]
                let relation = node.relations.joined(separator: " · ")
                Button { trail.append(node.id) } label: {
                    VStack(spacing: 3) {
                        Text(verbatim: node.name).lineLimit(1).truncationMode(.middle)
                        Text(verbatim: relation).font(FlightDeck.TypeScale.caption)
                            .foregroundStyle(FlightDeck.muted).lineLimit(1)
                    }
                    .padding(.horizontal, 6)
                    .frame(width: 142, height: 46)
                    .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: 8))
                    .contentShape(Rectangle())
                }
                .buttonStyle(ControlStyle())
                .help(node.name + " · " + relation)
                .position(points[i])
            }
        }
        .frame(width: 506, height: 300)
    }
}
