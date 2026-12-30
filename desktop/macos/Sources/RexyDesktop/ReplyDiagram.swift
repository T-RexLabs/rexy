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

    @State private var showSource = false
    @State private var expanded = false

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Label("Flowchart", systemImage: "point.3.connected.trianglepath.dotted")
                    .font(FlightDeck.TypeScale.secondary.weight(.medium))
                Spacer()
                Button(showSource ? "Diagram" : "Source") { showSource.toggle() }
                    .buttonStyle(ControlStyle())
                    .help(showSource ? "Show diagram" : "Show Mermaid source")
                Button { expanded = true } label: { Image(systemName: "arrow.up.left.and.arrow.down.right") }
                    .iconControl("Expand diagram")
            }
            .buttonStyle(.plain).font(FlightDeck.TypeScale.secondary)
            .foregroundStyle(FlightDeck.muted)
            .padding(.horizontal, 12).padding(.vertical, 9)
            Hairline()
            if showSource {
                FencedCode(language: "mermaid", source: source)
            } else {
                ViewThatFits(in: .horizontal) {
                    drawing(horizontal: chart.horizontal)
                    if chart.horizontal { drawing(horizontal: false) }
                    ScrollView(.horizontal) { drawing(horizontal: chart.horizontal) }
                }
                .padding(18)
                .frame(maxWidth: .infinity)
            }
        }
        .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(FlightDeck.rule))
        .sheet(isPresented: $expanded) {
            VStack {
                HStack {
                    Text("Flowchart").font(FlightDeck.TypeScale.heading)
                    Spacer()
                    Button("Done") { expanded = false }.keyboardShortcut(.cancelAction)
                }
                ScrollView([.horizontal, .vertical]) {
                    drawing(horizontal: chart.horizontal).padding(24)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(FlightDeck.field)
            }
            .padding(16).frame(width: 780, height: 540)
        }
    }

    private func drawing(horizontal: Bool) -> some View {
        let count = CGFloat(chart.layers.count)
        let breadth = CGFloat(chart.layers.map(\.count).max() ?? 1)
        let labeled = chart.edges.contains { $0.label != nil }
        let compact = chart.labels.values.allSatisfy { $0.count <= 14 }
        let w: CGFloat = compact ? 106 : 140
        let h: CGFloat = compact ? 38 : 60
        let longest = CGFloat(chart.edges.compactMap { $0.label?.count }.max() ?? 0)
        let dx = w + (horizontal ? 32 + longest * 7 : max(22, longest * 14 + 20 - w))

        let dy = h + (labeled ? 58 : 36)
        let width = (horizontal ? count : breadth) * dx - dx + w
        let height = (horizontal ? breadth : count) * dy - dy + h
        var centers = [String: CGPoint]()
        for (i, layer) in chart.layers.enumerated() {
            for (j, id) in layer.enumerated() {
                let position = CGFloat(j) - CGFloat(layer.count - 1) / 2
                centers[id] = horizontal
                    ? CGPoint(x: w / 2 + dx * CGFloat(i), y: height / 2 + position * dy)
                    : CGPoint(x: width / 2 + position * dx, y: h / 2 + dy * CGFloat(i))
            }
        }
        // Connectors have no independent interaction. Draw them in one pass
        // while keeping node labels native for wrapping, scaling and tooltips.
        let points = centers
        return ZStack(alignment: .topLeading) {
            Canvas { context, _ in
                for edge in chart.edges {
                    guard let from = points[edge.start], let to = points[edge.end] else { continue }
                    connector(&context, from, to, edge.label, horizontal: horizontal, w: w, h: h)
                }
            }
            ForEach(chart.layers.flatMap { $0 }, id: \.self) { id in
                let start = !chart.edges.contains { $0.end == id }
                let end = !chart.edges.contains { $0.start == id }
                let color = start ? FlightDeck.working : end ? FlightDeck.success : FlightDeck.text
                let shape = RoundedRectangle(cornerRadius: start || end ? h / 2 : 8, style: .continuous)
                Text(verbatim: chart.labels[id] ?? id)
                    .font(FlightDeck.TypeScale.secondary.weight(.medium))
                    .foregroundStyle(color).multilineTextAlignment(.center)
                    .lineLimit(3).minimumScaleFactor(0.85)
                    .padding(.horizontal, 8).frame(width: w, height: h)
                    .background(start || end ? color.opacity(0.09) : FlightDeck.panel, in: shape)
                    .overlay(shape.strokeBorder(start || end ? color.opacity(0.42) : FlightDeck.line.opacity(0.6)))
                    .help(chart.labels[id] ?? id)
                    .position(points[id] ?? .zero)
            }
        }
        .frame(width: width, height: height)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(chart.edges.map { edge in
            [chart.labels[edge.start] ?? edge.start, edge.label, chart.labels[edge.end] ?? edge.end]
                .compactMap { $0 }.joined(separator: " to ")
        }.joined(separator: ". "))
    }

    private func connector(_ context: inout GraphicsContext, _ from: CGPoint, _ to: CGPoint, _ label: String?, horizontal: Bool, w: CGFloat, h: CGFloat) {
        let a = CGPoint(x: from.x + (horizontal ? w / 2 : 0), y: from.y + (horizontal ? 0 : h / 2))
        let b = CGPoint(x: to.x - (horizontal ? w / 2 : 0), y: to.y - (horizontal ? 0 : h / 2))
        let middle = CGPoint(x: (a.x + b.x) / 2, y: (a.y + b.y) / 2)
        let line = Path { p in
            p.move(to: a)
            p.addCurve(to: b, control1: horizontal ? CGPoint(x: middle.x, y: a.y) : CGPoint(x: a.x, y: middle.y),
                       control2: horizontal ? CGPoint(x: middle.x, y: b.y) : CGPoint(x: b.x, y: middle.y))
        }
        context.stroke(line, with: .color(FlightDeck.line), lineWidth: 1.5)
        let arrow = Path { p in
            p.move(to: CGPoint(x: b.x - (horizontal ? 8 : 4), y: b.y - (horizontal ? 4 : 8)))
            p.addLine(to: b)
            p.addLine(to: CGPoint(x: b.x + (horizontal ? -8 : 4), y: b.y + (horizontal ? 4 : -8)))
        }
        context.stroke(arrow, with: .color(FlightDeck.muted), lineWidth: 1.5)
        if let label {
            let text = Text(verbatim: label).font(FlightDeck.TypeScale.caption).foregroundColor(FlightDeck.emphasis)
            let size = context.resolve(text).measure(in: CGSize(width: 400, height: 24))
            let box = CGRect(x: middle.x - size.width / 2, y: middle.y - size.height / 2, width: size.width, height: size.height)
            context.fill(Capsule().path(in: box.insetBy(dx: -5, dy: -3)), with: .color(FlightDeck.field))
            context.draw(text, at: middle)
        }
    }
}
