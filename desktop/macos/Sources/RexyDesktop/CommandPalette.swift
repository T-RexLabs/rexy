import SwiftUI

extension DesktopModel {
    private static let recentCommandKey = "desktop.recentCommands.v1"

    var recentCommands: [DesktopCommand] {
        let ids = historyDefaults.stringArray(forKey: Self.recentCommandKey) ?? []
        return ids.compactMap(DesktopCommand.init(rawValue:))
    }

    func recordCommand(_ command: DesktopCommand) {
        let recent = [command] + recentCommands.filter { $0 != command }
        historyDefaults.set(recent.prefix(5).map(\.rawValue), forKey: Self.recentCommandKey)
    }

    var suggestedCommands: [DesktopCommand] {
        var items: [DesktopCommand] = []
        if disconnected { items.append(.reconnect) }
        if paused { items.append(.resume) }
        if providerFailure != nil { items.append(.retry) }
        if generating { items += [.compose, .pause] }
        if review.pending > 0 { items.append(.changes) }
        if !annotations.isEmpty { items.append(.reviewContext) }
        if commandBrowser != nil { items += [.annotate, .address] }
        if DesktopCommand.find.info(self).enabled { items.append(.find) }
        if !hasProject { items += [.openProject, .newProject, .attach] }
        else { items += [.preview, .files, .browser] }
        return items
    }
}

struct PaletteRow: Identifiable {
    let id: DesktopCommand
    let info: DesktopCommand.Info
    let section: String

    @MainActor
    static func rows(_ model: DesktopModel, query: String) -> [Self] {
        let available = DesktopCommand.allCases.compactMap { id -> Self? in
            guard id != .palette else { return nil }
            let info = id.info(model)
            guard info.enabled else { return nil }
            return Self(id: id, info: info, section: info.group.rawValue)
        }
        let words = query.lowercased().split(whereSeparator: \.isWhitespace).map(String.init)
        if !words.isEmpty {
            return available.compactMap { row -> (Self, Int)? in
                guard let score = row.score(words) else { return nil }
                return (row, score)
            }.sorted { $0.1 > $1.1 }.map(\.0)
        }

        var rest = Dictionary(uniqueKeysWithValues: available.map { ($0.id, $0) })
        var rows: [Self] = []
        func append(_ ids: [DesktopCommand], section: String, limit: Int) {
            var count = 0
            for id in ids {
                guard let row = rest.removeValue(forKey: id) else { continue }
                rows.append(Self(id: id, info: row.info, section: section))
                count += 1
                if count == limit { break }
            }
        }
        append(model.suggestedCommands, section: "Suggested", limit: 3)
        append(model.recentCommands, section: "Recent", limit: 5)
        for group in DesktopCommand.Group.allCases {
            rows += available.filter { $0.info.group == group && rest[$0.id] != nil }
        }
        return rows
    }

    private func score(_ words: [String]) -> Int? {
        let name = info.title.lowercased()
        let aliases = info.keywords + " " + info.group.rawValue.lowercased()
        var score = 0
        for word in words {
            if name.hasPrefix(word) { score += 12 }
            else if name.contains(word) { score += 9 }
            else if aliases.contains(word) { score += 6 }
            else {
                var remaining = name[...]
                for character in word {
                    guard let index = remaining.firstIndex(of: character) else { return nil }
                    remaining = remaining[remaining.index(after: index)...]
                }
                score += 1
            }
        }
        return score
    }
}

struct CommandPalette: View {
    @EnvironmentObject private var model: DesktopModel
    @State var query: String
    @FocusState private var focused: Bool
    @State private var selected: DesktopCommand?
    @State private var hovered: DesktopCommand?
    let choose: (DesktopCommand) -> Void

    var body: some View {
        let rows = PaletteRow.rows(model, query: query)
        let current = rows.first(where: { $0.id == selected })?.id ?? rows.first?.id
        VStack(spacing: 0) {
            SearchField(prompt: "Search commands", icon: "command", query: $query, focused: $focused,
                        navigate: navigate)
            Hairline()
            if rows.isEmpty {
                EmptyPane(title: "No matching commands", icon: "command", detail: "Try a different command or clear the search.")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollViewReader { reader in
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 2) {
                            ForEach(Array(rows.enumerated()), id: \.element.id) { index, row in
                                if query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty &&
                                    (index == 0 || rows[index - 1].section != row.section) {
                                    Text(row.section).font(FlightDeck.TypeScale.secondary.weight(.medium))
                                        .foregroundStyle(FlightDeck.muted)
                                        .padding(.horizontal, FlightDeck.Spacing.row).padding(.top, FlightDeck.Spacing.small).padding(.bottom, FlightDeck.Spacing.tight)
                                }
                                button(row, active: current == row.id).id(row.id)
                            }
                        }
                        .padding(FlightDeck.Spacing.small)
                    }
                    .onChange(of: current) {
                        if let current { reader.scrollTo(current) }
                    }
                }
            }
            Hairline()
            SearchFooter(action: "Run", hasResults: !rows.isEmpty) {
                Text("Command Palette")
            }
        }
        .onChange(of: query) { selected = nil }
    }

    private func button(_ row: PaletteRow, active: Bool) -> some View {
        Button { choose(row.id) } label: {
            HStack(spacing: FlightDeck.Spacing.row) {
                Image(systemName: row.info.symbol).frame(width: 18)
                    .foregroundStyle(active ? FlightDeck.accent : FlightDeck.muted)
                    .accessibilityHidden(true)
                Text(row.info.title).lineLimit(1)
                Spacer()
                if row.id == .changes && model.review.pending > 0 {
                    Text("\(model.review.pending) pending").foregroundStyle(FlightDeck.accent)
                }
                if let keys = row.info.keys {
                    Text(keys).font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                }
            }
            .padding(.horizontal, FlightDeck.Spacing.row).frame(height: 34)
            .background(active ? FlightDeck.active : hovered == row.id ? FlightDeck.panel : .clear,
                        in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            .contentShape(Rectangle())
        }
        .onHover { inside in
            if inside { hovered = row.id }
            else if hovered == row.id { hovered = nil }
        }
        .accessibilityAddTraits(active ? .isSelected : [])
    }

    private func navigate(_ key: KeyEquivalent) {
        let rows = PaletteRow.rows(model, query: query)
        guard !rows.isEmpty else { return }
        let index = rows.firstIndex { $0.id == selected } ?? 0
        if key == .return {
            choose(rows[index].id)
        } else {
            let next = index + (key == .downArrow ? 1 : -1)
            if rows.indices.contains(next) { selected = rows[next].id }
        }
    }
}
