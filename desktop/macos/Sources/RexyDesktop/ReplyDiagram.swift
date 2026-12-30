import SwiftUI

/// A bounded, non-executable subset of Mermaid. Show the original fence for other syntax.
struct Flowchart {
    struct Edge {
        let start: String
        let end: String
        let label: String?
    }

    let layers: [[String]]
    let labels: [String: String]
    let edges: [Edge]
    let horizontal: Bool

    init?(_ source: String) {
        guard source.utf8.count <= 4096 else { return nil }
        let lines = source.split { $0 == ";" || $0.isNewline }
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty && !$0.hasPrefix("%%") }
        guard let header = lines.first?.split(separator: " "), header.count == 2,
              ["flowchart", "graph"].contains(header[0]), ["LR", "TD", "TB"].contains(header[1]) else { return nil }
        horizontal = header[1] == "LR"
        var order = [String]()
        var labels = [String: String]()
        var edges = [Edge]()
        for line in lines.dropFirst() {
            var previous: String?
            for item in line.components(separatedBy: "-->") {
                var value = item.trimmingCharacters(in: .whitespaces)
                var label: String?
                if value.first == "|", let end = value.dropFirst().firstIndex(of: "|"), previous != nil {
                    label = String(value[value.index(after: value.startIndex)..<end])
                    value = value[value.index(after: end)...].trimmingCharacters(in: .whitespaces)
                }
                let id = String(value.prefix { $0.isLetter || $0.isNumber || $0 == "_" || $0 == "-" })
                guard !id.isEmpty, id.count <= 32, label?.count ?? 0 <= 20 else { return nil }
                let suffix = value.dropFirst(id.count)
                if !suffix.isEmpty {
                    guard let left = suffix.first, let right = suffix.last,
                          ["[]", "()", "{}"].contains(String([left, right])) else { return nil }
                    let name = suffix.dropFirst().dropLast().trimmingCharacters(in: CharacterSet(charactersIn: "\" "))
                    guard !name.isEmpty, name.count <= 42, !name.contains("<") else { return nil }
                    labels[id] = name
                }
                if !order.contains(id) { order.append(id) }
                if let previous { edges.append(Edge(start: previous, end: id, label: label)) }
                previous = id
                guard order.count <= 16, edges.count <= 20 else { return nil }
            }
        }
        guard !edges.isEmpty else { return nil }
        var layers = [[String]]()
        while !order.isEmpty {
            let layer = order.filter { id in !edges.contains { $0.end == id && order.contains($0.start) } }
            guard !layer.isEmpty else { return nil }
            layers.append(layer)
            order.removeAll { layer.contains($0) }
        }
        self.layers = layers
        self.labels = labels
        self.edges = edges
    }
}

struct ReplyDiagram: View {
    let chart: Flowchart
    let source: String

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ViewThatFits(in: .horizontal) {
                drawing(horizontal: chart.horizontal)
                if chart.horizontal { drawing(horizontal: false) }
                ScrollView(.horizontal) { drawing(horizontal: chart.horizontal) }
            }
            DisclosureGroup("Diagram source") { FencedCode(language: "mermaid", source: source) }
                .font(FlightDeck.TypeScale.secondary)
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
    }

    private func drawing(horizontal: Bool) -> some View {
        let count = CGFloat(chart.layers.count)
        let breadth = CGFloat(chart.layers.map(\.count).max() ?? 1)
        let labeled = chart.edges.contains { $0.label != nil }
        let dx: CGFloat = horizontal && labeled ? 252 : 154
        let dy: CGFloat = labeled ? 110 : 92
        let width = (horizontal ? count : breadth) * dx - dx + 132
        let height = (horizontal ? breadth : count) * dy - dy + 60
        var centers = [String: CGPoint]()
        for (i, layer) in chart.layers.enumerated() {
            for (j, id) in layer.enumerated() {
                let position = CGFloat(j) - CGFloat(layer.count - 1) / 2
                centers[id] = horizontal
                    ? CGPoint(x: 66 + dx * CGFloat(i), y: height / 2 + position * dy)
                    : CGPoint(x: width / 2 + position * dx, y: 30 + dy * CGFloat(i))
            }
        }
        return ZStack(alignment: .topLeading) {
            ForEach(chart.edges.indices, id: \.self) { i in
                let edge = chart.edges[i]
                if let from = centers[edge.start], let to = centers[edge.end] {
                    connector(from, to, edge.label, horizontal: horizontal)
                }
            }
            ForEach(chart.layers.flatMap { $0 }, id: \.self) { id in
                Text(verbatim: chart.labels[id] ?? id)
                    .font(FlightDeck.TypeScale.secondary).multilineTextAlignment(.center)
                    .lineLimit(3).minimumScaleFactor(0.82)
                    .padding(4).frame(width: 132, height: 60)
                    .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(FlightDeck.working.opacity(0.5)))
                    .position(centers[id] ?? .zero)
            }
        }
        .frame(width: width, height: height)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(chart.edges.map { edge in
            [chart.labels[edge.start] ?? edge.start, edge.label, chart.labels[edge.end] ?? edge.end]
                .compactMap { $0 }.joined(separator: " to ")
        }.joined(separator: ". "))
    }

    private func connector(_ from: CGPoint, _ to: CGPoint, _ label: String?, horizontal: Bool) -> some View {
        let a = CGPoint(x: from.x + (horizontal ? 66 : 0), y: from.y + (horizontal ? 0 : 30))
        let b = CGPoint(x: to.x - (horizontal ? 66 : 0), y: to.y - (horizontal ? 0 : 30))
        let middle = CGPoint(x: (a.x + b.x) / 2, y: (a.y + b.y) / 2)
        return Group {
            Path { p in
                p.move(to: a)
                p.addCurve(to: b, control1: horizontal ? CGPoint(x: middle.x, y: a.y) : CGPoint(x: a.x, y: middle.y),
                           control2: horizontal ? CGPoint(x: middle.x, y: b.y) : CGPoint(x: b.x, y: middle.y))
            }
            .stroke(FlightDeck.working, lineWidth: 1.5)
            Image(systemName: horizontal ? "arrowtriangle.right.fill" : "arrowtriangle.down.fill")
                .font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.working)
                .position(x: b.x - (horizontal ? 5 : 0), y: b.y - (horizontal ? 0 : 5))
            if let label {
                Text(verbatim: label).font(FlightDeck.TypeScale.caption)
                    .padding(2).background(FlightDeck.field).position(middle)
            }
        }
    }
}
