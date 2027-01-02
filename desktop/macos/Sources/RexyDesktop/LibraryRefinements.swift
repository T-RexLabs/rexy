import SwiftUI

extension LibraryFilters {
    var summary: [String] {
        var labels = [ownership?.rawValue, source?.rawValue, availability?.rawValue].compactMap { $0 }
        if created != .any { labels.append("Created · " + created.rawValue) }
        if modified != .any { labels.append("Modified · " + modified.rawValue) }
        labels += tags.sorted().map { "#" + $0 }
        if let status { labels.append(status) }
        if under != nil { labels.append("Under page") }
        return labels
    }
}

struct LibraryRefinements: View {
    @ObservedObject var location: LibraryLocation
    let members: [LibraryItem]
    @State private var showing = false

    var body: some View {
        let count = location.filters.summary.count
        Button { showing.toggle() } label: {
            filterLabel(count == 0 ? "Filters" : "Filters (\(count))",
                        icon: "line.3.horizontal.decrease", active: count > 0)
        }
        .buttonStyle(.plain).fixedSize()
        .popover(isPresented: $showing, arrowEdge: .bottom) {
            LibraryFilterPanel(location: location, members: members)
        }
    }
}

private struct LibraryFilterPanel: View {
    @ObservedObject var location: LibraryLocation
    let members: [LibraryItem]
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Text("Filters").font(FlightDeck.TypeScale.heading)
                Spacer()
                Button("Reset filters") { location.clearFilters() }
                    .buttonStyle(ControlStyle(size: .compact))
            }
            Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 9) {
                choice("Ownership", $location.filters.ownership, LibraryOwnership.allCases)
                choice("Origin", $location.filters.source, LibrarySource.allCases)
                choice("Source", $location.filters.availability, LibraryAvailability.allCases)
                period("Created", $location.filters.created)
                period("Modified", $location.filters.modified)
                properties
            }
            .foregroundStyle(FlightDeck.muted)
            HStack {
                Text("Dates use the local copy or linked message.").font(FlightDeck.TypeScale.caption)
                    .foregroundStyle(FlightDeck.muted)
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
            }
        }
        .font(FlightDeck.TypeScale.interface)
        .padding(16).frame(width: 336).background(FlightDeck.field)
    }

    private func choice<T: RawRepresentable & Hashable>(_ title: String, _ value: Binding<T?>,
                                                        _ options: [T]) -> some View where T.RawValue == String {
        GridRow {
            Text(title)
            Picker(title, selection: value) {
                Text("Any").tag(T?.none)
                ForEach(options, id: \.self) { Text($0.rawValue).tag(Optional($0)) }
            }.labelsHidden()
        }
    }

    private func period(_ title: String, _ value: Binding<LibraryPeriod>) -> some View {
        GridRow {
            Text(title)
            Picker(title, selection: value) {
                ForEach(LibraryPeriod.allCases, id: \.self) { Text($0.rawValue).tag($0) }
            }.labelsHidden()
        }
    }

    @ViewBuilder private var properties: some View {
        let tags = Set(members.flatMap { $0.page?.tags ?? [] }.map { $0.lowercased() }).union(location.filters.tags)
        let statuses = Set(members.compactMap(\.page?.status)).subtracting([""])
        let parents = Set(members.compactMap(\.page?.parent))
        if !tags.isEmpty {
            GridRow {
                Text("Tags")
                Menu(location.filters.tags.isEmpty ? "Any" : location.filters.tags.sorted().joined(separator: ", ")) {
                    Button("Clear tags") { location.filters.tags = [] }
                    Divider()
                    ForEach(tags.sorted(), id: \.self) { tag in
                        Toggle(tag, isOn: Binding(get: { location.filters.tags.contains(tag) }, set: { on in
                            if on { location.filters.tags.insert(tag) } else { location.filters.tags.remove(tag) }
                        }))
                    }
                }.lineLimit(1).accessibilityLabel("Match all selected tags")
            }
        }
        if !statuses.isEmpty {
            GridRow {
                Text("Status")
                Picker("Status", selection: $location.filters.status) {
                    Text("Any").tag(String?.none)
                    ForEach(statuses.sorted(), id: \.self) { Text(verbatim: $0).tag(Optional($0)) }
                }.labelsHidden()
            }
        }
        if !location.adding, location.base != nil || location.filters.filter != nil, !parents.isEmpty {
            GridRow {
                Text("Under")
                Picker("Under", selection: $location.filters.under) {
                    Text("All pages").tag(UUID?.none)
                    ForEach(members.filter { $0.page.map { parents.contains($0.id) } == true }) { item in
                        Text(verbatim: item.name).tag(item.page?.id)
                    }
                }.labelsHidden()
            }
        }
    }
}
