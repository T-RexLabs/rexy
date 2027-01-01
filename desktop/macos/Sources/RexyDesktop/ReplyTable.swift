import SwiftUI

struct ReplySort {
    private(set) var column: Int?
    private(set) var descending = false

    func markdown(_ rows: [[String]]) -> String {
        guard let header = rows.first else { return "" }
        func line(_ values: [String]) -> String {
            "| " + values.map { $0.replacingOccurrences(of: "|", with: "\\|") }.joined(separator: " | ") + " |"
        }
        let rule = line(Array(repeating: "---", count: header.count))
        return ([line(header), rule] + order(rows).map { line(rows[$0]) }).joined(separator: "\n")
    }

    mutating func cycle(_ index: Int) {
        if column != index { column = index; descending = false }
        else if !descending { descending = true }
        else { column = nil; descending = false }
    }

    func order(_ rows: [[String]]) -> [Int] {
        let indices = Array(rows.indices.dropFirst())
        guard let column, rows.allSatisfy({ $0.indices.contains(column) }) else { return indices }
        let labels = indices.map { index in
            let raw = rows[index][column]
            return (try? AttributedString(markdown: raw)).map { String($0.characters) } ?? raw
        }
        let numbers = labels.compactMap { text -> Double? in
            let raw = text.trimmingCharacters(in: CharacterSet(charactersIn: "$£€% "))
            let value = raw.range(of: #"^[+-]?\d{1,3}(,\d{3})+(\.\d+)?$"#, options: .regularExpression) != nil
                ? raw.replacingOccurrences(of: ",", with: "") : raw.replacingOccurrences(of: ",", with: ".")
            guard let number = Double(value), number.isFinite else { return nil }
            return number
        }
        return labels.indices.sorted { left, right in
            let (a, b) = descending ? (right, left) : (left, right)
            if labels.count == numbers.count { return numbers[a] < numbers[b] }
            return labels[a].localizedStandardCompare(labels[b]) == .orderedAscending
        }.map { indices[$0] }
    }
}

struct ReplyTable<Cell: View>: View {
    let rows: [[String]]
    let bodySize: CGFloat
    let cell: (String) -> Cell
    var save: ((String) -> Void)? = nil
    @State private var sort = ReplySort()

    var body: some View {
        // Each row divides the same finite width equally. Avoid measuring
        // every cell against its peers when a table enters the viewport.
        let columns = CGFloat(rows[0].count)
        let readableWidth = columns * (bodySize * 7 + 34)
        let fullWidth = columns * (245 + 24)
        ViewThatFits(in: .horizontal) {
            grid.frame(minWidth: readableWidth, idealWidth: readableWidth, maxWidth: fullWidth)
            // Some compact tables fit below the wrapping threshold. Size
            // those columns to their content before allowing overflow.
            ScrollView(.horizontal) { intrinsicGrid }
        }
        .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
        .clipShape(RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
        .overlay(RoundedRectangle(cornerRadius: FlightDeck.Radius.row).strokeBorder(FlightDeck.rule))
        .contextMenu {
            Button("Copy table as Markdown") { _ = CopyCodeButton.copy(sort.markdown(rows)) }
            if let save { Button("Save table to Library…") { save(sort.markdown(rows)) } }
            if sort.column != nil { Button("Original order") { sort = ReplySort() } }
        }
    }

    private var grid: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .top, spacing: 0) { headers }
                .background(FlightDeck.panel)
            ForEach(sort.order(rows), id: \.self) { row in
                Hairline()
                HStack(alignment: .top, spacing: 0) { cells(row) }
            }
        }
    }

    private var intrinsicGrid: some View {
        Grid(alignment: .topLeading, horizontalSpacing: 0, verticalSpacing: 0) {
            GridRow { headers }.background(FlightDeck.panel)
            ForEach(sort.order(rows), id: \.self) { row in
                Hairline().gridCellUnsizedAxes(.horizontal)
                GridRow { cells(row) }
            }
        }
    }

    private var headers: some View {
        ForEach(rows[0].indices, id: \.self) { column in header(column) }
    }

    private func cells(_ row: Int) -> some View {
        ForEach(rows[row].indices, id: \.self) { column in
            cell(rows[row][column])
                .frame(minWidth: 0, maxWidth: 245, alignment: .leading)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 12).padding(.vertical, 8)
        }
    }

    private func header(_ column: Int) -> some View {
        let active = sort.column == column
        let label = rows[0][column]
        let title = (try? AttributedString(markdown: label)).map { String($0.characters) } ?? label
        let next = !active ? "Sort ascending" : sort.descending ? "Restore original order" : "Sort descending"
        return Button { sort.cycle(column) } label: {
            HStack(spacing: 6) {
                Text(verbatim: title).font(FlightDeck.TypeScale.interface.weight(.semibold))
                    .multilineTextAlignment(.leading)
                Image(systemName: active ? (sort.descending ? "chevron.down" : "chevron.up") : "chevron.up.chevron.down")
                    .font(FlightDeck.TypeScale.caption)
                    .foregroundStyle(active ? FlightDeck.accent : FlightDeck.muted)
            }
            .frame(minWidth: 0, maxWidth: 245, alignment: .leading)
            .padding(.horizontal, 12).padding(.vertical, 8)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(next)
        .accessibilityLabel(title)
        .accessibilityValue(active ? (sort.descending ? "Descending" : "Ascending") : "Unsorted")
        .accessibilityHint(next)
    }
}
