import RexyClient
import SwiftUI

/// A request may have several files and several revisions. Only an attributed
/// message and the saved parent digest establish a revision relationship.
struct ChangeHistory {
    enum Filter: String, CaseIterable {
        case all = "All", pending = "Pending", applied = "Applied", rejected = "Rejected", other = "Other"

        func includes(_ edit: EditSummary) -> Bool {
            switch self {
            case .all: true
            case .pending: edit.state == .pending
            case .applied: edit.state == .applied
            case .rejected: edit.state == .rejected
            case .other: ![.pending, .applied, .rejected].contains(edit.state)
            }
        }
    }

    struct Row: Identifiable {
        let edit: EditSummary
        let parent: Int64?
        let caption: String
        var id: Int64 { edit.id }
    }

    struct Group: Identifiable {
        let id: Int64
        let title: String
        var rows: [Row]
    }

    let groups: [Group]
    let rows: [Int64: Row]
    let versions: [String: [Row]]

    init(items: [EditSummary], sources: [Int64: Int64], messages: [Event], offline: Bool,
         filter: Filter, query: String) {
        let edits = Dictionary(uniqueKeysWithValues: items.map { ($0.id, $0) })
        let wanted = Set(sources.values)
        var requests = [Int64: String]()
        for message in messages where message.kind == "user" && wanted.contains(message.sequence) {
            requests[message.sequence] = message.text
        }
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        var groups = [Group]()
        var positions = [Int64: Int]()
        var roots = [Int64: Int64]()
        var rows = [Int64: Row]()
        for edit in items.sorted(by: { $0.id < $1.id }) {
            let source = sources[edit.id]
            let text = source.flatMap { requests[$0] } ?? ""
            let parent = ReviewRequest.parent(of: text, among: edits).flatMap { $0 < edit.id ? $0 : nil }
            let caption = ReviewRequest.caption(text, offline: offline) ?? ReviewRequest.chatCaption(text) ?? text
            // Positive sequence numbers group sibling edits, negative IDs keep
            // unattributed operations separate even when they touch the same path.
            roots[edit.id] = parent.flatMap { roots[$0] } ?? source ?? -edit.id
            rows[edit.id] = Row(edit: edit, parent: parent, caption: caption)
        }
        for row in rows.values.sorted(by: { $0.id > $1.id }) {
            guard filter.includes(row.edit), let root = roots[row.id],
                  term.isEmpty || [row.edit.path, row.caption, "#\(row.id)"].contains(where: {
                      $0.localizedStandardContains(term)
                  }) else { continue }
            if let index = positions[root] {
                groups[index].rows.append(row)
            } else {
                let original = requests[root] ?? ""
                let caption = ReviewRequest.caption(original, offline: offline) ?? ReviewRequest.chatCaption(original) ?? original
                let fallback = root > 0 ? "Request \(root)" : "Edit #\(row.id)"
                positions[root] = groups.count
                groups.append(Group(id: root, title: caption.isEmpty ? fallback : caption, rows: [row]))
            }
        }
        versions = Dictionary(grouping: rows.values, by: { $0.edit.path })
        self.rows = rows
        self.groups = groups
    }
}

struct ChangeHistoryView: View {
    @EnvironmentObject private var model: DesktopModel
    @Bindable var review: ReviewModel
    @State private var comparison: [Int64] = []

    var body: some View {
        let history = ChangeHistory(items: review.items, sources: review.sources, messages: model.transcript.messages,
                                    offline: model.offline, filter: review.historyFilter, query: review.historyQuery)
        VStack(spacing: 0) {
            if comparison.count == 2, let first = history.rows[comparison[0]], let second = history.rows[comparison[1]] {
                EditComparison(first: first, second: second, review: review) { comparison = [] }
            } else if let id = comparison.first, let row = history.rows[id] {
                chooseVersion(row, from: history.versions[row.edit.path] ?? [])
            } else {
                controls
                Hairline()
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 14) {
                        if history.groups.isEmpty && !review.fetchingHistory {
                            Text(review.items.isEmpty ? "No project edits in this chat." : "No matching edits in loaded history.")
                                .foregroundStyle(FlightDeck.muted)
                        }
                        ForEach(history.groups) { group in
                            VStack(alignment: .leading, spacing: 4) {
                                Text(verbatim: group.title).font(FlightDeck.TypeScale.interface.weight(.medium))
                                    .lineLimit(2).help(group.title).padding(.horizontal, 8)
                                ForEach(group.rows) { row in
                                    entry(row, history: history)
                                }
                            }
                        }
                        if let issue = review.historyIssue {
                            Text(issue).foregroundStyle(FlightDeck.warning)
                            Button("Retry") { fetch(more: review.historyBefore != nil) }
                        } else if review.fetchingHistory {
                            ProgressView().controlSize(.small)
                        } else if review.historyBefore != nil {
                            Button("Load older edits") { fetch(more: true) }
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading).padding(12)
                }
                .measureScrolling(.editHistoryScroll)
            }
        }
        .font(FlightDeck.TypeScale.secondary)
        .task {
            if let session = model.sessionID, let server = model.workspace {
                await review.loadHistory(session: session, on: server)
            }
        }
    }

    private func fetch(more: Bool) {
        guard let session = model.sessionID, let server = model.workspace else { return }
        Task { await review.loadHistory(session: session, on: server, more: more) }
    }

    private var controls: some View {
        VStack(spacing: 10) {
            HStack {
                Image(systemName: "magnifyingglass").foregroundStyle(FlightDeck.muted)
                TextField("Find a file, request or #", text: $review.historyQuery)
                    .textFieldStyle(.plain)
                if !review.historyQuery.isEmpty {
                    Button { review.historyQuery = "" } label: { Image(systemName: "xmark.circle.fill") }
                        .iconControl("Clear search", size: .compact)
                }
                Picker("Filter edits", selection: $review.historyFilter) {
                    ForEach(ChangeHistory.Filter.allCases, id: \.self) { filter in
                        Text(filter.rawValue).tag(filter)
                    }
                }.labelsHidden().fixedSize()
            }
        }.padding(12)
    }

    private func chooseVersion(_ row: ChangeHistory.Row, from versions: [ChangeHistory.Row]) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Compare #\(row.id) with…").font(FlightDeck.TypeScale.interface.weight(.medium))
                Spacer()
                Button("Cancel") { comparison = [] }
            }
            Text(verbatim: row.edit.path).lineLimit(1).truncationMode(.middle)
            Hairline()
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 4) {
                    ForEach(versions.sorted { $0.id > $1.id }) { candidate in
                        if candidate.id != row.id {
                            Button { comparison = [candidate.id, row.id].sorted() } label: {
                                VStack(alignment: .leading, spacing: 4) {
                                    Text("#\(candidate.id) · \(review.status(candidate.edit))")
                                    Text(verbatim: candidate.caption.replacingOccurrences(of: "\n\n", with: " · "))
                                        .foregroundStyle(FlightDeck.muted).lineLimit(2)
                                }.frame(maxWidth: .infinity, alignment: .leading).padding(8)
                            }.buttonStyle(ControlStyle())
                        }
                    }
                }
            }
        }.padding(12)
    }

    private func entry(_ row: ChangeHistory.Row, history: ChangeHistory) -> some View {
        let edit = row.edit
        let selected = review.selected == row.id
        return HStack(spacing: 6) {
            Button { model.showEdits(edit) } label: {
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text(verbatim: edit.path).lineLimit(1).truncationMode(.middle)
                        Spacer(minLength: 4)
                        Text(review.status(edit)).foregroundStyle(edit.state.color).fixedSize()
                    }
                    HStack(spacing: 6) {
                        Text("#\(row.id)").monospacedDigit()
                        if let parent = row.parent {
                            Text("Revision of #\(parent)")
                        } else if let undo = edit.undoOf {
                            Text("Reverses #\(undo)")
                        }
                        if selected { Text("Selected").foregroundStyle(FlightDeck.accent) }
                    }.foregroundStyle(FlightDeck.muted)
                    if row.parent != nil {
                        Text(verbatim: row.caption.components(separatedBy: "\n\n").dropFirst().joined(separator: " "))
                            .foregroundStyle(FlightDeck.muted).lineLimit(2)
                    }
                    if let sample = review.alternatives[row.id] {
                        Text(verbatim: sample).font(FlightDeck.TypeScale.code).lineLimit(2)
                            .foregroundStyle(FlightDeck.inlineCode)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(8).contentShape(Rectangle())
            }
            .buttonStyle(ControlStyle())
            .accessibilityAddTraits(selected ? .isSelected : [])
            .help("Review #\(row.id) · \(edit.path)")
            .disabled(review.deciding || model.disconnected)
            if let versions = history.versions[edit.path], versions.count > 1 {
                let partner = versions.count == 2 ? versions.first(where: { $0.id != row.id }) : nil
                Button {
                    if let partner { comparison = [partner.id, row.id].sorted() }
                    else { comparison = [row.id] }
                } label: { Image(systemName: "rectangle.split.2x1") }
                .iconControl("Compare #\(row.id)" + (partner.map { " with #\($0.id)" } ?? " with another edit"))
            }
        }
        .padding(.trailing, 6)
        .background(selected ? FlightDeck.selection : FlightDeck.panel, in: RoundedRectangle(cornerRadius: 8))
    }
}
