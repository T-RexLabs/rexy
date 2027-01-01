import Charts
import SwiftUI

/// Accept a complete, small DOT edge list. Refuse styling, HTML and
/// subgraphs instead of silently omitting part of the user's graph.
enum DotEdges {
    static func drawing(_ input: String) -> String? {
        guard input.utf8.count <= 8192,
              let graph = input.wholeMatch(of: #/\s*(digraph|graph)(?:\s+[a-zA-Z_]\w*)?\s*\{([^{}]+)\}\s*/#) else { return nil }
        let directed = graph.1 == "digraph"
        var lines = ["flowchart LR"]
        var ids = [String: Int]()
        for edge in graph.2.split(whereSeparator: { $0 == ";" || $0.isNewline }) {
            if edge.allSatisfy(\.isWhitespace) { continue }
            var statement = String(edge)
            var caption: String?
            if let label = statement.wholeMatch(of: #/([^\[\]]+)\[\s*label\s*=\s*"([\p{L}\d_ .?!-]{1,80})"\s*\]\s*/#) {
                statement = String(label.1)
                caption = String(label.2)
            }
            let nodes = statement.components(separatedBy: directed ? "->" : "--")
            guard nodes.count > 1, nodes.count <= 32 else { return nil }
            var parts = [String]()
            for node in nodes {
                var label = node.trimmingCharacters(in: .whitespaces)
                if label.hasPrefix("\""), label.hasSuffix("\""), label.count >= 2 {
                    label = String(label.dropFirst().dropLast())
                    guard label.wholeMatch(of: #/[\p{L}\d_ .-]{1,60}/#) != nil else { return nil }
                } else if label.wholeMatch(of: #/[a-zA-Z_][a-zA-Z_0-9]{0,59}|\d{1,20}/#) == nil {
                    return nil
                }
                if let id = ids[label] {
                    parts.append("n\(id)")
                } else {
                    let id = ids.count
                    ids[label] = id
                    parts.append("n\(id)[\"\(label)\"]")
                }
            }
            let arrow = directed ? "-->" : "---"
            let separator = caption.map { " \(arrow)|\($0)| " } ?? " \(arrow) "
            lines.append(parts.joined(separator: separator))
            guard ids.count <= 48, lines.count <= 65 else { return nil }
        }
        return lines.count > 1 ? lines.joined(separator: "\n") : nil
    }
}

struct ReplySeries: Decodable {
    enum Kind: String, Decodable { case bar, line, area, point }
    struct Point: Decodable {
        let label: String
        let value: Double
    }
    let type: Kind
    let title: String
    let data: [Point]

    static func parse(_ source: String) -> Self? {
        guard source.utf8.count <= 16_384, source.contains("\"data\"") else { return nil }
        let bytes = Data(source.utf8)
        guard let fields = try? JSONSerialization.jsonObject(with: bytes) as? [String: Any],
              fields.count == 3, let points = fields["data"] as? [[String: Any]],
              points.allSatisfy({ $0.count == 2 }),
              let series = try? JSONDecoder().decode(Self.self, from: bytes),
              (1...96).contains(series.data.count), (1...120).contains(series.title.trimmingCharacters(in: .whitespacesAndNewlines).count),
              series.type == .bar || series.type == .point || series.data.count >= 2,
              Set(series.data.map(\.label)).count == series.data.count,
              series.data.allSatisfy({ !$0.label.isEmpty && $0.label.count <= 64 && abs($0.value) <= 1e15 }) else { return nil }
        return series
    }
}

struct ReplyPlot: View {
    let series: ReplySeries
    let source: String
    @State private var selected: String?
    private enum Mode: String, CaseIterable { case chart = "Chart", data = "Data", source = "Source" }
    @State private var mode: Mode

    init(series: ReplySeries, source: String, showSource: Bool = false) {
        self.series = series
        self.source = source
        _mode = State(initialValue: showSource ? .source : .chart)
    }
    @State private var expanded = false

    @ViewBuilder private func graph(height: CGFloat, selection: String?) -> some View {
        Chart(series.data, id: \.label) { point in
            let x = PlottableValue.value("Label", point.label)
            let y = PlottableValue.value("Value", point.value)
            switch series.type {
            case .area:
                // Only the line carries data. Counting the fill doubles the spoken total.
                AreaMark(x: x, y: y).opacity(0.25).accessibilityHidden(true)
                LineMark(x: x, y: y).symbol(.circle)
            case .line: LineMark(x: x, y: y).symbol(.circle)
            case .bar: BarMark(x: x, y: y).cornerRadius(3)
            case .point: PointMark(x: x, y: y)
            }
            if selection == point.label {
                RuleMark(x: x).foregroundStyle(FlightDeck.muted).accessibilityHidden(true)
            }
        }
        .foregroundStyle(FlightDeck.accent)
        .frame(height: height)
    }

    private var modes: some View {
        Picker("Chart view", selection: $mode) {
            ForEach(Mode.allCases, id: \.self) { Text($0.rawValue).tag($0) }
        }.labelsHidden().pickerStyle(.segmented).fixedSize()
    }

    @ViewBuilder private var tools: some View {
        CopyCodeButton(source: source)
        VisualExport(type: .png, bytes: image)
        Button { expanded = true } label: { Image(systemName: "arrow.up.left.and.arrow.down.right") }
            .iconControl("Expand chart", size: .compact)
    }

    private func image() -> Data? {
        let view = VStack(alignment: .leading, spacing: 16) {
            Text(verbatim: series.title).font(FlightDeck.TypeScale.heading)
            graph(height: 400, selection: nil)
        }.padding(24).frame(width: 840).foregroundStyle(FlightDeck.text)
            .background(FlightDeck.field).environment(\.colorScheme, .dark)
        let renderer = ImageRenderer(content: view)
        renderer.scale = 2
        guard let cg = renderer.cgImage else { return nil }
        return NSBitmapImageRep(cgImage: cg).representation(using: .png, properties: [:])
    }

    private func plot(height: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            graph(height: height, selection: selected)
                .chartXSelection(value: $selected)
                .onAppear { DesktopTelemetry.interaction(.chart) }
            Text(verbatim: series.data.first(where: { $0.label == selected }).map {
                "\($0.label) · \($0.value.formatted(.number.precision(.significantDigits(1...15))))"
            } ?? "Select a value to inspect it")
            .lineLimit(2).font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(verbatim: series.title).font(FlightDeck.TypeScale.label)
                .fixedSize(horizontal: false, vertical: true)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { modes; Spacer(minLength: 0); tools }
                VStack(alignment: .leading, spacing: 5) {
                    modes
                    HStack { Spacer(minLength: 0); tools }
                }
            }
            .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
            .buttonStyle(ControlStyle(size: .compact))
            if mode == .source {
                FencedCode(language: "json", source: source, showsHeader: false)
            } else if mode == .data {
                ReplyTable(rows: [["Label", "Value"]] + series.data.map { [$0.label, String($0.value)] },
                           bodySize: NSFont.systemFontSize, cell: { Text(verbatim: $0).textSelection(.enabled) })
            } else {
                plot(height: 190)
            }
        }
        .padding(12)
        .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
        .sheet(isPresented: $expanded) {
            VStack {
                HStack {
                    Text(verbatim: series.title).font(FlightDeck.TypeScale.heading)
                    Spacer()
                    VisualExport(type: .png, bytes: image)
                    Button("Done") { expanded = false }.keyboardShortcut(.cancelAction)
                }
                plot(height: 400)
            }.frame(width: 720).padding(20)
        }
    }
}

struct ReplyChecklist: View {
    struct Entry {
        let label: String
        let checked: Bool

        static func parse(_ paragraph: String) -> [Entry]? {
            guard paragraph.hasPrefix("- [") || paragraph.hasPrefix("* [") else { return nil }
            let lines = paragraph.components(separatedBy: "\n")
            guard lines.count <= 100 else { return nil }
            var result = [Entry]()
            for line in lines {
                guard let match = line.wholeMatch(of: #/[-*] \[([ xX])\] (.+)/#) else { return nil }
                result.append(Entry(label: String(match.2), checked: match.1 != " "))
            }
            return result
        }
    }

    let entries: [Entry]
    let formatted: [String: AttributedString]
    @EnvironmentObject private var model: DesktopModel
    let shared: ReplySelection?
    @State private var local = ReplySelection()
    private var changes: Set<Int> {
        get { (shared ?? local).indices }
        nonmutating set { (shared ?? local).indices = newValue }
    }

    private func checked(_ i: Int) -> Bool { entries[i].checked != changes.contains(i) }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(entries.indices, id: \.self) { i in
                Toggle(isOn: Binding(get: { checked(i) }, set: { value in
                    if value == entries[i].checked { changes.remove(i) }
                    else { changes.insert(i) }
                })) {
                    Text(formatted[entries[i].label] ?? AttributedString(entries[i].label))
                        .strikethrough(checked(i))
                }.toggleStyle(.checkbox)
            }
            HStack {
                Text("\(entries.indices.filter(checked).count) of \(entries.count) · Local only")
                    .help("Checks last while this conversation is open. Copy the list to keep them.")
                Spacer()
                Button("Copy checklist") {
                    let text = entries.indices.map { "- [\(checked($0) ? "x" : " ")] \(entries[$0].label)" }.joined(separator: "\n")
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(text, forType: .string)
                }.buttonStyle(ControlStyle(size: .compact))
            }.font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
        }
        .environment(\.openURL, OpenURLAction { url in
            model.follow(url)
            return .handled
        })
    }
}
