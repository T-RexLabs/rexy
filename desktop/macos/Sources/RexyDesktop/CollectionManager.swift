import SwiftUI
import RexyClient

struct CollectionManager: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    @State private var chat: SidebarChat?
    @State private var groups = [KnowledgeCollection]()
    @State private var saved = [LibraryItem]()
    @State private var selected: UUID?
    @State private var enabled = Set<UUID>()
    @State private var editing: KnowledgeCollection?
    @State private var deleting = false
    @State private var query = ""
    @State private var meanings = false
    @State private var membersOnly = false
    @State private var loaded = false
    @State private var error: String?

    private var current: KnowledgeCollection? { groups.first { $0.id == selected } }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Label("Knowledge collections", systemImage: "books.vertical").font(FlightDeck.TypeScale.title)
                Spacer()
                if let chat {
                    Picker("Chat matching", selection: Binding(get: { meanings }, set: { value in
                        meanings = value
                        model.setMeanings(value, in: chat)
                    })) {
                        Text("Keywords + meaning").tag(true)
                        Text("Keywords only").tag(false)
                    }.fixedSize().disabled(chat != model.activeChat || model.busy)
                        .help("Applies to all collections enabled in this chat")
                }
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }.padding(16)
            Hairline()
            HStack(spacing: 0) {
                VStack(alignment: .leading, spacing: 8) {
                    Button { editing = KnowledgeCollection(name: "") } label: {
                        Label("New collection", systemImage: "plus")
                    }.buttonStyle(ControlStyle()).foregroundStyle(FlightDeck.accent).disabled(!loaded)
                        .padding(.leading, 8).padding(.vertical, 6)
                    ScrollView {
                        LazyVStack(spacing: 4) {
                            ForEach(groups) { group in
                                Button {
                                    selected = group.id
                                    query = ""
                                    membersOnly = false
                                } label: {
                                    HStack {
                                        Image(systemName: "folder")
                                        Text(verbatim: group.name).lineLimit(1)
                                        Spacer()
                                        if enabled.contains(group.id) {
                                            Image(systemName: "checkmark.circle.fill").foregroundStyle(FlightDeck.accent)
                                                .accessibilityLabel("In use")
                                        }
                                        Text("\(group.members.count)").foregroundStyle(FlightDeck.muted)
                                    }.padding(9).contentShape(Rectangle())
                                        .background(group.id == selected ? FlightDeck.selection : .clear,
                                                    in: RoundedRectangle(cornerRadius: 8))
                                }.buttonStyle(ControlStyle()).help(group.name)
                            }
                        }
                    }
                }.padding(10).frame(width: 212)
                Rectangle().fill(FlightDeck.rule).frame(width: 1)
                if let current { details(current) }
                else if !loaded && error == nil { ProgressView().frame(maxWidth: .infinity) }
                else {
                    ContentUnavailableView("Collect saved work", systemImage: "folder.badge.plus",
                        description: Text("Create a collection, then choose saved Library items. Each chat starts with retrieval off."))
                }
            }
            if let error {
                Hairline()
                Text(error).foregroundStyle(FlightDeck.warning).padding(10)
            }
        }
        .frame(width: min(810, (NSScreen.main?.visibleFrame.width ?? 940) - 80),
               height: min(536, (NSScreen.main?.visibleFrame.height ?? 700) - 112))
        .foregroundStyle(FlightDeck.text).background(FlightDeck.background)
        .task {
            chat = model.activeChat
            if let chat {
                enabled = model.enabledCollections(in: chat)
                meanings = model.usesMeanings(in: chat)
            }
            do {
                let store = try model.libraryStore()
                let (catalog, entries) = try await Task.detached { try (store.collections(), store.entries()) }.value
                groups = catalog
                selected = groups.first(where: { enabled.contains($0.id) })?.id ?? groups.first?.id
                saved = entries.items
                loaded = true
                if entries.incomplete { error = "Some saved items are unavailable." }
            } catch { self.error = error.localizedDescription }
        }
        .sheet(item: $editing) { group in
            CollectionNameEditor(group: group) { changed in
                try update(changed)
                selected = changed.id
                query = ""
                membersOnly = false
            }
        }
        .alert("Delete collection?", isPresented: $deleting) {
            Button("Cancel", role: .cancel) {}
            Button("Delete", role: .destructive) {
                guard let current else { return }
                do {
                    try commit(groups.filter { $0.id != current.id })
                    selected = groups.first?.id
                    query = ""
                    membersOnly = false
                } catch { self.error = error.localizedDescription }
            }
        } message: { Text("All chats will stop using this collection. Saved items and sent messages stay on this Mac.") }
    }

    private func details(_ group: KnowledgeCollection) -> some View {
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let rows = saved.filter { (!membersOnly || group.contains($0)) && $0.matches(term) }
        return VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text(verbatim: group.name).font(FlightDeck.TypeScale.heading).lineLimit(1)
                Spacer()
                Menu {
                    Button("Rename…") { editing = group }
                    Button("Delete collection…", role: .destructive) { deleting = true }
                } label: { Image(systemName: "ellipsis") }
                    .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                    .accessibilityLabel("Collection actions")
            }
            Toggle("Use in this chat", isOn: Binding(get: { enabled.contains(group.id) }, set: { on in
                guard let chat, chat == model.activeChat else { return }
                if on { enabled.insert(group.id) } else { enabled.remove(group.id) }
                model.setCollections(enabled, in: chat)
            })).toggleStyle(.switch).disabled(chat == nil || chat != model.activeChat || model.busy)
            Text(meanings
                 ? "Rexy checks keywords and related English words on this Mac. Review matching excerpts in the composer before sending."
                 : "Rexy checks keywords on this Mac. Review matching excerpts in the composer before sending.")
                .fixedSize(horizontal: false, vertical: true).foregroundStyle(FlightDeck.muted)
            Hairline()
            HStack {
                TextField("Search saved items", text: $query)
                Picker("Show", selection: $membersOnly) {
                    Text("All saved").tag(false)
                    Text("In collection").tag(true)
                }.labelsHidden().pickerStyle(.segmented).frame(width: 205)
            }
            if rows.isEmpty {
                ContentUnavailableView(saved.isEmpty ? "No saved items" : "No matching items", systemImage: "bookmark",
                    description: Text(saved.isEmpty ? "Bookmark a reply or save a copy in Library first." :
                                        "Try All saved or clear your search."))
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 4) {
                        ForEach(rows) { item in
                            Toggle(isOn: Binding(get: { group.contains(item) }, set: { include in
                                var changed = group
                                changed.set(item, included: include)
                                do { try update(changed) } catch { self.error = error.localizedDescription }
                            })) {
                                HStack(spacing: 10) {
                                    Image(systemName: item.kind.symbol).frame(width: 22)
                                    VStack(alignment: .leading, spacing: 3) {
                                        Text(verbatim: item.name).lineLimit(1)
                                        Text(verbatim: item.project + " · " + item.conversation)
                                            .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted).lineLimit(1)
                                    }
                                    Spacer()
                                }.contentShape(Rectangle())
                            }.toggleStyle(.checkbox).padding(.vertical, 5)
                                .help(item.kind == .image ? "Manual attachment only" : String(item.text.prefix(450)))
                        }
                    }
                }
            }
            Text("Membership changes apply to all chats using this collection.")
                .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
        }.padding(18).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(FlightDeck.field)
    }

    private func update(_ changed: KnowledgeCollection) throws {
        var next = groups
        if let i = next.firstIndex(where: { $0.id == changed.id }) { next[i] = changed }
        else { next.append(changed) }
        try commit(next)
    }

    private func commit(_ next: [KnowledgeCollection]) throws {
        guard model.activeChat == chat else { throw ClientError("Reopen collections in the current chat.") }
        let store = try model.libraryStore()
        guard try store.collections() == groups else { throw ClientError("Collections changed. Reopen to refresh.") }
        try store.writeCollections(next)
        groups = next
        enabled.formIntersection(next.map(\.id))
        if let chat { model.setCollections(enabled, in: chat) }
        error = nil
    }
}

private struct CollectionNameEditor: View {
    @Environment(\.dismiss) private var dismiss
    @State var group: KnowledgeCollection
    let save: (KnowledgeCollection) throws -> Void
    @State private var error: String?
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Collection name").font(FlightDeck.TypeScale.heading)
            TextField("Name", text: $group.name).focused($focused)
            if let error { Text(error).foregroundStyle(FlightDeck.warning) }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Save") {
                    group.name = group.name.trimmingCharacters(in: .whitespacesAndNewlines)
                    do { try save(group); dismiss() } catch { self.error = error.localizedDescription }
                }.keyboardShortcut(.defaultAction).disabled(group.name.isEmpty)
            }
        }.padding(20).frame(width: 360).background(FlightDeck.field).onAppear { focused = true }
    }
}
