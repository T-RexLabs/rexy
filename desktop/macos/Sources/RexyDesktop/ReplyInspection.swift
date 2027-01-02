import SwiftUI

/// The transcript is immutable. Only the two views of this message block share inspection state.
@Observable
final class ReplyInspection {
    enum Mode: String, CaseIterable { case chart = "Chart", data = "Data", source = "Source" }
    var mode: Mode?
    var point: String?
    var sort = ReplySort()
    var filter = ""
    var metric: Int?

    // Share navigation only. Files, network consent and players belong to the open preview.
    var slide = 0
    var page = 0
    var diagramSource = false

    func resetTable() {
        sort = ReplySort()
        filter = ""
        metric = nil
    }

    func visible(_ rows: [[String]], formatted: [String: AttributedString] = [:]) -> [[String]] {
        guard let header = rows.first else { return [] }
        let query = filter.trimmingCharacters(in: .whitespacesAndNewlines)
        if query.isEmpty && sort.column == nil { return rows }
        var result = [header]
        for i in sort.order(rows, formatted: formatted) {
            if query.isEmpty || rows[i].contains(where: {
                Self.label($0, formatted).localizedStandardContains(query)
            }) { result.append(rows[i]) }
        }
        return result
    }

    static func label(_ raw: String, _ formatted: [String: AttributedString]) -> String {
        formatted[raw].map { String($0.characters) } ?? raw
    }
}

/// A comparison uses one unit and one distinct category per row. Ambiguous
/// separators, ranges and missing values stay as text in the original table.
struct TableComparison {
    struct Bar {
        let label: String
        let text: String
        let value: Double
    }
    let column: Int
    let name: String
    let bars: [Bar]

    static func options(_ rows: [[String]], formatted: [String: AttributedString] = [:]) -> [Self] {
        guard (2...97).contains(rows.count), let header = rows.first, header.count >= 2,
              rows.allSatisfy({ $0.count == header.count }) else { return [] }
        let labels = rows.dropFirst().map { ReplyInspection.label($0[0], formatted) }
        guard labels.allSatisfy({ !$0.isEmpty && $0.count <= 80 }),
              Set(labels).count == labels.count else { return [] }
        return header.indices.dropFirst().compactMap { column in
            let name = ReplyInspection.label(header[column], formatted)
            guard !name.isEmpty else { return nil }
            var bars = [Bar]()
            var unit: String?
            for (row, label) in zip(rows.dropFirst(), labels) {
                let text = ReplyInspection.label(row[column], formatted)
                guard text.utf8.count <= 40,
                      let match = text.wholeMatch(of: #/([$£€]?)([+-]?[0-9]+(?:\.[0-9]+)?)(%?)/#),
                      match.1.isEmpty || match.3.isEmpty,
                      let value = Double(match.2), abs(value) <= 1e15 else { return nil }
                let suffix = String(match.1) + match.3
                if let unit, unit != suffix { return nil }
                unit = suffix
                bars.append(Bar(label: label, text: text, value: value))
            }
            return Self(column: column, name: name, bars: bars)
        }
    }
}

struct ComparisonBars: View {
    let comparison: TableComparison
    var body: some View {
        let values = comparison.bars.map(\.value)
        let low = min(0, values.min() ?? 0)
        let high = max(0, values.max() ?? 0)
        let span = high > low ? high - low : 1
        VStack(alignment: .leading, spacing: 12) {
            Text(verbatim: comparison.name).font(FlightDeck.TypeScale.interface.weight(.semibold))
            ForEach(comparison.bars, id: \.label) { bar in
                VStack(spacing: 5) {
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Text(verbatim: bar.label).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 0)
                        Text(verbatim: bar.text).monospacedDigit().textSelection(.enabled)
                    }
                    GeometryReader { proxy in
                        let width = max(0, proxy.size.width - 1)
                        let zero = width * (-low / span)
                        let length = width * (abs(bar.value) / span)
                        ZStack(alignment: .leading) {
                            Capsule().fill(FlightDeck.rule)
                            RoundedRectangle(cornerRadius: 2).fill(FlightDeck.accent)
                                .frame(width: length).offset(x: bar.value < 0 ? zero - length : zero)
                            Rectangle().fill(FlightDeck.muted).frame(width: 1).offset(x: zero)
                        }
                    }.frame(height: 7).accessibilityHidden(true)
                }.accessibilityElement(children: .combine)
            }
        }
        .font(FlightDeck.TypeScale.interface).padding(12)
    }
}
