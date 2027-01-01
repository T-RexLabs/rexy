import Charts
import SwiftUI

/// Accept a complete, small DOT edge list. Refuse attributes, HTML and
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
            let nodes = edge.components(separatedBy: directed ? "->" : "--")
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
            lines.append(parts.joined(separator: directed ? " --> " : " --- "))
            guard ids.count <= 48, lines.count <= 65 else { return nil }
        }
        return lines.count > 1 ? lines.joined(separator: "\n") : nil
    }
}

struct ReplySeries: Decodable {
    enum Kind: String, Decodable { case bar, line }
    struct Point: Decodable {
        let label: String
        let value: Double
    }
    let type: Kind
    let title: String
    let data: [Point]

    static func parse(_ source: String) -> Self? {
        guard source.utf8.count <= 16_384,
              let series = try? JSONDecoder().decode(Self.self, from: Data(source.utf8)),
              (1...96).contains(series.data.count), series.title.count <= 120,
              series.type == .bar || series.data.count >= 2,
              Set(series.data.map(\.label)).count == series.data.count,
              series.data.allSatisfy({ !$0.label.isEmpty && $0.label.count <= 64 && abs($0.value) <= 1e15 }) else { return nil }
        return series
    }
}

struct ReplyPlot: View {
    let series: ReplySeries
    let source: String
    @State private var selected: String?
    @State private var showingCode = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(verbatim: series.title).font(FlightDeck.TypeScale.label)
                Spacer()
                Button(showingCode ? "Chart" : "Source") { showingCode.toggle() }
                    .buttonStyle(ControlStyle(size: .compact))
                CopyCodeButton(source: source)
            }
            if showingCode {
                FencedCode(language: "json", source: source, showsHeader: false)
            } else {
                Chart(series.data, id: \.label) { point in
                    if series.type == .line {
                        LineMark(x: .value("Label", point.label), y: .value("Value", point.value))
                            .symbol(.circle)
                    } else {
                        BarMark(x: .value("Label", point.label), y: .value("Value", point.value))
                            .cornerRadius(3)
                    }
                    if selected == point.label {
                        RuleMark(x: .value("Label", point.label)).foregroundStyle(FlightDeck.muted)
                    }
                }
                .foregroundStyle(FlightDeck.accent)
                .chartXSelection(value: $selected)
                .onAppear { DesktopTelemetry.interaction(.chart) }
                .frame(height: 190)
                Text(verbatim: series.data.first(where: { $0.label == selected }).map {
                    "\($0.label) · \($0.value.formatted(.number.precision(.significantDigits(1...12))))"
                } ?? "Select a value to inspect it")
                .lineLimit(1).font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
            }
        }
        .padding(12)
        .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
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
    @State private var changes = Set<Int>()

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
                    .help("Checks last while this view is open. Copy the list to keep them.")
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
