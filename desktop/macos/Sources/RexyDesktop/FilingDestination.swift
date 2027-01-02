import SwiftUI

struct FilingDestination: View {
    @EnvironmentObject private var model: DesktopModel
    let item: LibraryItem
    @Binding var filing: LibraryFiling?
    @Binding var error: String?
    @State private var groups = [KnowledgeCollection]()
    @State private var base: UUID?
    @State private var scope: LibraryScope?
    @State private var append = false
    @State private var picking = false
    @State private var search = ""
    @State private var existing: LibraryItem?
    @State private var loadedID: String?
    @State private var initialized = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Picker("Destination", selection: $base) {
                Text("Library only").tag(UUID?.none)
                ForEach(groups) { Text(verbatim: $0.name).tag(Optional($0.id)) }
            }
            if base != nil {
                if item.kind != .image {
                    Picker("Action", selection: $append) {
                        Text(existing == nil ? "New page" : "Use saved copy").tag(false)
                        Text("Append to page").tag(true)
                    }.pickerStyle(.segmented).labelsHidden()
                }
                if let scope, scope.group.id == base {
                    if append || existing == nil {
                        HStack {
                            Text(append ? "Page" : "Parent")
                            Button {
                                search = ""
                                picking = true
                            } label: {
                                HStack {
                                    Text(verbatim: filing?.target?.page.flatMap { page in
                                        scope.outline.rows.first { $0.id == page.id }?.label
                                    } ?? (append ? "Choose a page…" : "Top level"))
                                        .lineLimit(1)
                                    Spacer()
                                    Image(systemName: "chevron.up.chevron.down")
                                }
                            }.popover(isPresented: $picking) { options(scope) }
                        }
                    }
                    if append, let target = filing?.target {
                        let shared = groups.filter { $0.id != base && $0.contains(target) }.map(\.name)
                        if !shared.isEmpty {
                            Text("Also updates this page in " + shared.joined(separator: ", "))
                                .foregroundStyle(FlightDeck.warning)
                        }
                    }
                } else if error == nil { ProgressView().controlSize(.small) }
            }
            if let existing, !append {
                Text(verbatim: "Already saved as “\(existing.name)”. Your edits will be kept.")
                    .foregroundStyle(FlightDeck.muted)
                let home = groups.first { $0.id == base && $0.contains(existing) } ??
                    groups.first(where: { $0.contains(existing) })
                OpenFiledPage(receipt: LibraryReceipt(reply: item.reference, item: existing,
                                                      base: home?.id, appended: false), fromSheet: true)
                    .id(existing.id)
            }
        }
        .task {
            do {
                let store = try model.libraryStore()
                groups = try await Task.detached { try store.collections() }.value
                if let id = model.libraryDiscussion?.group, groups.contains(where: { $0.id == id }) {
                    base = id
                }
                initialized = true
                reset()
            } catch { self.error = error.localizedDescription }
        }
        .task(id: item.id) {
            loadedID = nil
            filing = nil
            do {
                let store = try model.libraryStore()
                let key = item.digest
                let copy = await Task.detached { store.entry(key) }.value
                guard !Task.isCancelled else { return }
                existing = copy
                loadedID = item.id
                reset()
            } catch { self.error = error.localizedDescription }
        }
        .onChange(of: append) { reset() }
        .task(id: base) {
            scope = nil
            append = false
            reset()
            guard let group = groups.first(where: { $0.id == base }) else { return }
            do {
                let store = try model.libraryStore()
                let items = await Task.detached { group.members.keys.compactMap(store.entry) }.value
                guard !Task.isCancelled else { return }
                scope = LibraryScope(group, items: items)
                reset()
            } catch { self.error = error.localizedDescription }
        }
    }

    private func reset() {
        guard initialized, loadedID == item.id, scope?.group.id == base else { filing = nil; return }
        error = nil
        filing = LibraryFiling(groups: groups, base: base, append: append, existing: existing)
    }

    private func options(_ scope: LibraryScope) -> some View {
        let pages = scope.outline.rows.filter { row in
            (!append || scope.tree.pages[row.id]?.acceptsAppend == true) &&
                (search.isEmpty || row.label.localizedStandardContains(search))
        }
        return VStack(alignment: .leading) {
            TextField("Find a page", text: $search)
            if !append {
                Button("Top level") { filing?.target = nil; picking = false }
            }
            if pages.isEmpty { Text("No matching pages").foregroundStyle(FlightDeck.muted) }
            ScrollView {
                LazyVStack(alignment: .leading) {
                    ForEach(pages, id: \.id) { row in
                        Button {
                            filing?.target = scope.tree.pages[row.id]
                            picking = false
                            error = nil
                        } label: {
                            VStack(alignment: .leading) {
                                Text(verbatim: row.label).lineLimit(2)
                                if let parent = scope.outline.parents[row.id], let page = scope.tree.pages[parent] {
                                    Text(verbatim: page.name).font(FlightDeck.TypeScale.caption)
                                        .foregroundStyle(FlightDeck.muted)
                                }
                            }.frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
                        }.buttonStyle(ControlStyle())
                    }
                }
            }.frame(maxHeight: min(250, CGFloat(pages.count) * 46))
        }.padding(12).frame(width: 300)
    }
}
