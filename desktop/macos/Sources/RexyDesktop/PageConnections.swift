import SwiftUI

enum PageRelation: String, CaseIterable {
    case all = "All types", hierarchy = "Hierarchy", links = "Links"

    func includes(_ value: String) -> Bool {
        let branch = value == "Subpage" || value == "Parent"
        return self == .all || (self == .hierarchy) == branch
    }
}

struct PageNetwork {
    struct Node: Identifiable {
        let id: UUID
        let title: String
        let tags: Set<String>
        let edges: [UUID]
    }

    let nodes: [Node]

    init(_ tree: PageTree, relation: PageRelation) {
        nodes = tree.pages.keys.sorted().compactMap { id in
            guard let page = tree.pages[id] else { return nil }
            let edges = PageNeighbour.connections(tree, around: id)
                .filter { $0.relations.contains(where: relation.includes) }.map(\.id)
            return Node(id: id, title: page.name, tags: Set(page.page?.tags ?? []), edges: edges)
        }.sorted { $0.title.localizedStandardCompare($1.title) == .orderedAscending }
    }

    func visible(query: String, tag: String?) -> [Node] {
        nodes.filter { node in
            (tag.map(node.tags.contains) ?? true) && (query.isEmpty || node.title.localizedStandardContains(query))
        }
    }

    static func nearby(_ tree: PageTree, focus: UUID, depth: Int, relation: PageRelation) -> [PageNeighbour] {
        var seen: Set<UUID> = [focus]
        var frontier = [focus]
        var result = [PageNeighbour]()
        for distance in 1...max(1, depth) {
            var next = [UUID]()
            for page in frontier {
                for var node in PageNeighbour.connections(tree, around: page) {
                    node.relations = node.relations.filter(relation.includes)
                    guard !node.relations.isEmpty, seen.insert(node.id).inserted else { continue }
                    if distance > 1 { node.relations = ["\(distance) steps away"] }
                    result.append(node)
                    next.append(node.id)
                }
            }
            frontier = next
        }
        return result
    }
}

/// Each edge is drawn once. Keep the entire network in a single canvas
/// and use a lazy list for names, keyboard navigation and VoiceOver.
struct BaseMap: View {
    let nodes: [PageNetwork.Node]
    let focus: UUID
    let choose: (UUID) -> Void
    @State private var hovered: UUID?

    var body: some View {
        let active = hovered ?? focus
        let positions = layout()
        HStack(spacing: 10) {
            Canvas { context, _ in
                for node in nodes {
                    guard let point = positions[node.id] else { continue }
                    for other in node.edges where node.id < other {
                        guard let end = positions[other] else { continue }
                        var line = Path()
                        line.move(to: point)
                        line.addLine(to: end)
                        let highlight = node.id == active || other == active
                        context.stroke(line, with: .color(highlight ? FlightDeck.accent : FlightDeck.muted.opacity(0.35)),
                                       lineWidth: highlight ? 2 : 1)
                    }
                }
                for (id, point) in positions {
                    let r: CGFloat = active == id ? 7 : nodes.count > 80 ? 2 : 4
                    let circle = CGRect(x: point.x - r, y: point.y - r, width: 2 * r, height: 2 * r)
                    context.fill(Path(ellipseIn: circle), with: .color(id == active ? FlightDeck.accent : FlightDeck.inlineCode))
                }
            }
            .frame(width: 260, height: 260)
            .overlay {
                if nodes.count <= 6 {
                    ForEach(nodes) { node in
                        if let point = positions[node.id] {
                            Button { choose(node.id) } label: {
                                Text(verbatim: node.title).font(FlightDeck.TypeScale.caption)
                                    .foregroundStyle(node.id == active ? FlightDeck.accent : FlightDeck.text)
                                    .lineLimit(1).truncationMode(.middle).frame(width: 104)
                                    .background(FlightDeck.field)
                            }
                            .buttonStyle(.plain).help(node.title)
                            .position(x: min(208, max(52, point.x)), y: point.y + (point.y < 130 ? -17 : 17))
                        }
                    }
                }
            }
            .contentShape(Rectangle())
            .onTapGesture { point in
                if let id = positions.first(where: { hypot($0.value.x - point.x, $0.value.y - point.y) < 10 })?.key {
                    choose(id)
                }
            }
            .accessibilityHidden(true)
            ScrollView {
                LazyVStack(spacing: 2) {
                    ForEach(nodes) { node in
                        Button { choose(node.id) } label: {
                            HStack {
                                Text(verbatim: node.title).lineLimit(1)
                                Spacer()
                                Text("\(node.edges.count)").foregroundStyle(FlightDeck.muted)
                            }
                            .padding(6).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .background(node.id == active ? FlightDeck.selection : .clear, in: RoundedRectangle(cornerRadius: 6))
                        .help(node.title)
                        .onHover { inside in hovered = inside ? node.id : nil }
                    }
                }
            }
        }.frame(height: 300)
    }

    private func layout() -> [UUID: CGPoint] {
        var points = [UUID: CGPoint]()
        for (i, node) in nodes.enumerated() {
            let small = nodes.count <= 6
            let angle = small ? 2 * Double.pi * Double(i) / Double(nodes.count) - Double.pi / 2 : Double(i) * 2.399963
            let radius = small ? (nodes.count == 1 ? 0.0 : 100.0) : 118 * sqrt((Double(i) + 0.5) / Double(nodes.count))
            points[node.id] = CGPoint(x: 130 + cos(angle) * radius, y: 130 + sin(angle) * radius)
        }
        return points
    }
}
