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

    func order(_ rows: [[String]], formatted: [String: AttributedString] = [:]) -> [Int] {
        let indices = Array(rows.indices.dropFirst())
        guard let column, rows.allSatisfy({ $0.indices.contains(column) }) else { return indices }
        let labels = indices.map { index in
            let raw = rows[index][column]
            if let value = formatted[raw] { return String(value.characters) }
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
    var add: ((String) -> Void)? = nil
    var formatted: [String: AttributedString] = [:]
    var shared: ReplyInspection?
    var complete = true
    @State private var local = ReplyInspection()
    @Environment(\.readerPreview) private var preview
    @State private var filtering = false
    @FocusState private var focused: Bool
    private var state: ReplyInspection { shared ?? local }

    var body: some View {
        let visible = state.visible(rows, formatted: formatted)
        let count = visible.count - 1
        // Avoid classifying every partial row on every streaming update.
        let comparisons = complete ? TableComparison.options(visible, formatted: formatted) : []
        let active = comparisons.first { $0.column == state.metric }
        VStack(alignment: .leading, spacing: 0) {
            if complete {
                if preview && !filtering {
                    Color.clear.frame(height: FlightDeck.Control.compact + 8)
                } else {
                    toolbar(visible, options: comparisons, comparing: active != nil)
                }
                Hairline()
            }
            if count == 0 {
                Text("No matching rows").foregroundStyle(FlightDeck.muted)
                    .frame(maxWidth: .infinity).padding(14)
            } else if let comparison = active {
                ComparisonBars(comparison: comparison)
            } else {
                ReplyGrid(rows: visible, bodySize: bodySize, cell: cell, state: state)
            }
        }
        .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
        .clipShape(RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
        .overlay(RoundedRectangle(cornerRadius: FlightDeck.Radius.row).strokeBorder(FlightDeck.rule))
        .contextMenu { if complete { actions(visible) } }
    }

    private func toolbar(_ visible: [[String]], options: [TableComparison], comparing: Bool) -> some View {
        @Bindable var state = state
        let count = visible.count - 1
        return HStack(spacing: 6) {
            if filtering || !state.filter.isEmpty {
                TextField("Filter rows", text: $state.filter)
                    .textFieldStyle(.plain).focused($focused)
                    .onExitCommand { clearFilter() }
                    .onChange(of: focused) { if !focused { filtering = false } }
                Text("\(count) of \(rows.count - 1)").monospacedDigit().fixedSize()
                Button { clearFilter() } label: { Image(systemName: "xmark") }
                    .iconControl("Clear row filter", size: .compact)
            } else {
                Text(count == 1 ? "1 row" : "\(count) rows").fixedSize()
                Spacer(minLength: 0)
                Button {
                    filtering = true
                    focused = true
                    DesktopTelemetry.interaction(.tableFilter)
                } label: { Image(systemName: "line.3.horizontal.decrease") }
                    .iconControl("Filter rows", size: .compact)
            }
            if comparing {
                Button {
                    state.metric = nil
                } label: { Image(systemName: "tablecells") }
                    .iconControl("Return to table", size: .compact)
            } else if !options.isEmpty {
                Menu {
                    Section("Compare by") {
                        ForEach(options, id: \.column) { option in
                            Button {
                                state.metric = option.column
                                DesktopTelemetry.interaction(.tableCompare)
                            } label: { Text(verbatim: option.name) }
                        }
                    }
                } label: {
                    Image(systemName: "chart.bar").frame(width: 24, height: 22).contentShape(Rectangle())
                }
                .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                .accessibilityLabel("Compare columns").help("Compare values in a column")
            }
            Menu { actions(visible) } label: {
                Image(systemName: "ellipsis").frame(width: 24, height: 22).contentShape(Rectangle())
            }
            .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
            .accessibilityLabel("Table actions").help("Copy or reuse rows")
        }
        .padding(.leading, 12).padding(.trailing, 6).padding(.vertical, 4)
        .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
    }

    private func clearFilter() {
        filtering = false
        state.filter = ""
    }

    @ViewBuilder private func actions(_ visible: [[String]]) -> some View {
        if visible.count > 1 {
            Button("Copy table as Markdown") { _ = CopyCodeButton.copy(ReplySort().markdown(visible)) }
            if let add {
                Button(visible.count == 2 ? "Add row to message" : "Add \(visible.count - 1) rows to message") {
                    add(ReplySort().markdown(visible))
                }
            }
            if let save { Button("Save table to Library…") { save(ReplySort().markdown(visible)) } }
        }
        if state.sort.column != nil {
            Button("Original order") { state.sort = ReplySort() }
        }
        if state.metric != nil || !state.filter.isEmpty || state.sort.column != nil {
            Divider()
            Button("Reset table") { state.resetTable(); filtering = false }
        }
    }
}

private struct ReplyGrid<Cell: View>: View {
    let rows: [[String]]
    let bodySize: CGFloat
    let cell: (String) -> Cell
    let state: ReplyInspection
    private var sort: ReplySort { state.sort }
    private var inset: CGFloat { rows[0].count >= 4 ? 6 : 12 }

    var body: some View {
        // Each row divides the same finite width equally. Avoid measuring
        // every cell against its peers when a table enters the viewport.
        let columns = CGFloat(rows[0].count)
        // Short labels and numbers can fit beside chat without a horizontal scroller.
        let compact = columns >= 4 && rows.count <= 97 && rows.allSatisfy { row in
            row.allSatisfy { $0.utf8.count <= 6 }
        }
        let readableWidth = columns * (compact ? bodySize * 4 + 12 : bodySize * 7 + 34)
        let fullWidth = columns * (245 + 2 * inset)
        ViewThatFits(in: .horizontal) {
            grid.frame(minWidth: readableWidth, idealWidth: readableWidth, maxWidth: fullWidth)
            // Some compact tables fit below the wrapping threshold. Size
            // those columns to their content before allowing overflow.
            ScrollView(.horizontal) { intrinsicGrid }
        }
    }

    private var grid: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .top, spacing: 0) { headers }
                .background(FlightDeck.panel)
            ForEach(rows.indices.dropFirst(), id: \.self) { row in
                Hairline()
                HStack(alignment: .top, spacing: 0) { cells(row) }
            }
        }
    }

    private var intrinsicGrid: some View {
        Grid(alignment: .topLeading, horizontalSpacing: 0, verticalSpacing: 0) {
            GridRow { headers }.background(FlightDeck.panel)
            ForEach(rows.indices.dropFirst(), id: \.self) { row in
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
                .padding(.horizontal, inset).padding(.vertical, 8)
        }
    }

    private func header(_ column: Int) -> some View {
        let active = sort.column == column
        let label = rows[0][column]
        let title = (try? AttributedString(markdown: label)).map { String($0.characters) } ?? label
        let next = !active ? "Sort ascending" : sort.descending ? "Restore original order" : "Sort descending"
        return Button { state.sort.cycle(column) } label: {
            HStack(spacing: 3) {
                Text(verbatim: title).font(FlightDeck.TypeScale.interface.weight(.semibold))
                    .multilineTextAlignment(.leading)
                    .minimumScaleFactor(0.9)
                Image(systemName: active ? (sort.descending ? "chevron.down" : "chevron.up") : "chevron.up.chevron.down")
                    .font(FlightDeck.TypeScale.caption)
                    .foregroundStyle(active ? FlightDeck.accent : FlightDeck.muted)
            }
            .frame(minWidth: 0, maxWidth: 245, alignment: .leading)
            .padding(.horizontal, inset).padding(.vertical, 8)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(next)
        .accessibilityLabel(title)
        .accessibilityValue(active ? (sort.descending ? "Descending" : "Ascending") : "Unsorted")
        .accessibilityHint(next)
    }
}
