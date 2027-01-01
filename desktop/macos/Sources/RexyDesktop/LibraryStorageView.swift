import SwiftUI

enum StorageList: String, CaseIterable {
    case all = "Largest items", copies = "Saved copies", shared = "Shared", missing = "Chat unavailable", review = "Review"

    func shows(_ entry: LibraryUsage.Entry, period: LibraryRetention, now: Date) -> Bool {
        switch self {
        case .all: true
        case .copies: entry.item.ownership == .saved
        case .shared: entry.bases.count > 1
        case .missing: entry.missingChat
        case .review: period.includes(entry, now: now)
        }
    }
}

struct LibraryStorageView: View {
    @EnvironmentObject private var model: DesktopModel
    let catalog: LibraryCatalog
    let revision: UUID
    let incomplete: Bool
    @Binding var list: StorageList
    @Binding var preview: LibraryRetention?
    let open: (LibraryItem) -> Void
    let remove: ([LibraryItem]) -> Void
    let refresh: () -> Void
    let health: () -> Void

    @AppStorage("desktop.library.reviewDays") private var days = 0
    @State private var usage: LibraryUsage?
    @State private var failure: String?
    @State private var byBase = false
    @State private var selected = Set<String>()
    private var period: LibraryRetention { preview ?? LibraryRetention(rawValue: days) ?? .keep }

    var body: some View {
        Group {
            if let usage {
                report(usage)
            } else if let failure {
                VStack {
                    Text(verbatim: failure).foregroundStyle(FlightDeck.warning)
                    Button("Try again", action: refresh)
                }
            } else {
                ProgressView("Measuring storage…")
            }
        }
        .font(FlightDeck.TypeScale.interface)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: revision) { await measure() }
        .onChange(of: list) { selected = [] }
        .onChange(of: period) { selected = [] }
    }

    private func measure() async {
        let span = DesktopTelemetry.begin(.libraryStorage)
        defer { span?.end([.rows: usage?.entries.count ?? 0, .failed: failure == nil ? 0 : 1]) }
        failure = nil
        selected = []
        usage = nil
        do {
            let store = try model.libraryStore()
            let (items, groups, chats) = (catalog.saved, catalog.groups, catalog.chats)
            let scan = Task.detached(priority: .userInitiated) {
                try store.usage(saved: items, groups: groups, chats: chats)
            }
            let result = try await withTaskCancellationHandler { try await scan.value } onCancel: { scan.cancel() }
            if !Task.isCancelled { usage = result }
        } catch {
            if !Task.isCancelled { failure = error.localizedDescription }
        }
    }

    private var emptyMessage: String {
        switch list {
        case .all: "Save a copy or create a note to see it here."
        case .copies: "No saved copies."
        case .shared: "No items belong to more than one base."
        case .missing: "No saved copies have an unavailable chat."
        case .review: period == .keep ? "Choose a retention period above to preview older copies." : "No copies are due for review."
        }
    }

    private func report(_ usage: LibraryUsage) -> some View {
        let now = Date()
        let rows = usage.entries.filter { list.shows($0, period: period, now: now) }
        let chosen = rows.filter { selected.contains($0.id) && $0.canDelete }
        return VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    breakdown(usage)
                    Hairline()
                    retention(usage, now: now)
                    Hairline()
                    Picker("Show items", selection: $list) {
                        ForEach(StorageList.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                    }.labelsHidden().pickerStyle(.segmented)
                    if rows.isEmpty {
                        Text(emptyMessage)
                            .foregroundStyle(FlightDeck.muted).padding(.vertical, 12)
                    } else {
                        LazyVStack(spacing: 2) {
                            ForEach(rows) { entry in row(entry) }
                        }
                    }
                }
                .frame(maxWidth: 880, alignment: .leading)
                .padding(FlightDeck.Spacing.section)
                .frame(maxWidth: .infinity)
            }.measureScrolling(.libraryScroll)
            Hairline()
            HStack(spacing: 12) {
                let selectable = rows.filter(\.canDelete)
                let all = !chosen.isEmpty && chosen.count == selectable.count
                Button(all ? "Clear selection" : "Select all") {
                    selected = all ? [] : Set(selectable.map(\.id))
                }
                .disabled(selectable.isEmpty)
                if chosen.isEmpty {
                    Text(rows.count == 1 ? "1 item" : "\(rows.count) items")
                } else {
                    Text("\(chosen.count) selected · " + LibraryUsage.size(chosen.reduce(0) { $0 + $1.bytes }))
                }
                Spacer()
                Button("Delete from Library…") { remove(chosen.map(\.item)) }
                    .disabled(chosen.isEmpty)
                Button(action: refresh) { Image(systemName: "arrow.clockwise") }.iconControl("Refresh storage")
            }
            .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
            .buttonStyle(ControlStyle()).padding(.horizontal, FlightDeck.Spacing.section).frame(height: 48)
        }
    }

    private func breakdown(_ usage: LibraryUsage) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(LibraryUsage.size(usage.total)).font(FlightDeck.TypeScale.title)
                    .help("\(usage.total) bytes in this connection’s active Library")
                Text("in this Library").foregroundStyle(FlightDeck.muted)
                Spacer()
                Picker("Storage breakdown", selection: $byBase) {
                    Text("By type").tag(false)
                    Text("By base").tag(true)
                }.labelsHidden().pickerStyle(.segmented).fixedSize()
            }
            let totals = byBase ? usage.bases : usage.types
            if byBase && totals.isEmpty { Text("No items in knowledge bases.").foregroundStyle(FlightDeck.muted) }
            ForEach(totals) { group in
                HStack(spacing: 12) {
                    Text(verbatim: group.id).lineLimit(1).help(group.id)
                        .frame(maxWidth: 172, alignment: .leading)
                    ProgressView(value: Double(group.bytes), total: Double(max(1, usage.total)))
                        .progressViewStyle(.linear).tint(FlightDeck.accent)
                    Text(LibraryUsage.size(group.bytes)).monospacedDigit().frame(width: 84, alignment: .trailing)
                }
            }
            Text(byBase ? "Shared items appear in each base and count once in the total." :
                    "Includes pages, images and Library records. Linked chat items use no additional storage here.")
                .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
            if incomplete || usage.incomplete {
                Button(action: health) {
                    Label("Some Library data is unavailable. Check source health", systemImage: "exclamationmark.triangle")
                }.buttonStyle(ControlStyle(size: .compact)).foregroundStyle(FlightDeck.warning)
            }
        }
    }

    private func retention(_ usage: LibraryUsage, now: Date) -> some View {
        let count = usage.entries.lazy.filter { period.includes($0, now: now) }.count
        return VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Retention").font(FlightDeck.TypeScale.heading)
                Spacer()
                Picker("Retention", selection: Binding(get: { period }, set: {
                    preview = $0
                    list = $0 == .keep ? .all : .review
                })) {
                    ForEach(LibraryRetention.allCases, id: \.self) { Text($0.title).tag($0) }
                }.labelsHidden().fixedSize()
                if period.rawValue != days {
                    Button("Cancel") { preview = nil; list = .all }
                    Button("Save preference") { days = period.rawValue; preview = nil }
                }
            }
            Text(period == .keep ? "Nothing is deleted automatically." :
                    "\(count) due for review. Only saved copies outside bases qualify, based on their last edit. You choose what to delete.")
                .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
        }.buttonStyle(ControlStyle(size: .compact))
    }

    private func row(_ entry: LibraryUsage.Entry) -> some View {
        let item = entry.item
        var context = [item.ownership.rawValue]
        if let date = item.updatedAt { context.append(date.formatted(date: .abbreviated, time: .omitted)) }
        if !entry.bases.isEmpty { context.append(entry.bases.joined(separator: ", ")) }
        if entry.missingChat { context.append("Chat unavailable") }
        if entry.needsRecovery { context.append("Unsaved changes") }
        if entry.incomplete { context.append("Check source") }
        return HStack(spacing: 10) {
            Toggle(isOn: Binding(get: { selected.contains(entry.id) }, set: { on in
                if on { selected.insert(entry.id) } else { selected.remove(entry.id) }
            })) { Text("Select " + item.name) }.toggleStyle(.checkbox).labelsHidden().disabled(!entry.canDelete)
            Button { open(item) } label: {
                HStack(spacing: 10) {
                    Image(systemName: item.kind.symbol).frame(width: 20).foregroundStyle(FlightDeck.muted)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(verbatim: item.name).lineLimit(1).truncationMode(.middle)
                        Text(verbatim: context.joined(separator: " · ")).font(FlightDeck.TypeScale.secondary)
                            .foregroundStyle(FlightDeck.muted).lineLimit(1)
                    }
                    Spacer()
                    Text(LibraryUsage.size(entry.bytes)).monospacedDigit()
                }
                .frame(height: 46).contentShape(Rectangle())
            }
            .buttonStyle(ControlStyle(size: .compact))
            .help(([item.name] + context).joined(separator: " · "))
        }
    }
}
