import SwiftUI
import RexyClient

enum FactTab: String, Identifiable, CaseIterable {
    case saved = "Saved"
    case draft = "Draft matches"
    case last = "Last request"
    var id: Self { self }
}

struct MemoryView: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    let server: Workspace
    let chat: SidebarChat
    @State var tab: FactTab
    var back: (() -> Void)?

    @State private var page: FactPage?
    @State private var search = ""
    @State private var offset = 0
    @State private var reload = UUID()
    @State private var failure: String?
    @State private var notice: String?
    @State private var editing: FactDraft?
    @State private var forgetting: RememberedFact?
    @State private var saving = false

    private struct Lookup: Equatable {
        let tab: FactTab
        let query: String
        let offset: Int
        let reload: UUID
    }

    private var valid: Bool { model.activeChat == chat && model.workspace === server && !model.disconnected }
    private var scope: String { model.hasProject ? model.projectName : "Chats without a project" }
    private var connection: String { model.provider?.name ?? (model.offline ? "Offline" : "Configured") }

    var body: some View {
        let lookup = Lookup(tab: tab, query: search, offset: offset, reload: reload)
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                if let back {
                    Button(action: back) { Image(systemName: "chevron.left") }.iconControl("Back to Library")
                }
                Label(model.hasProject ? "Project memory" : "Personal memory", systemImage: "brain")
                    .font(FlightDeck.TypeScale.title)
                Text(scope + " · " + connection).lineLimit(1).truncationMode(.middle)
                    .foregroundStyle(FlightDeck.muted).help(scope)
                Spacer()
                Button { notice = nil; reload = UUID() } label: { Image(systemName: "arrow.clockwise") }
                    .iconControl("Refresh memory")
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }.padding(16)
            Hairline()
            HStack {
                Picker("Memory view", selection: $tab) {
                    ForEach(FactTab.allCases) { Text($0.rawValue).tag($0) }
                }.pickerStyle(.segmented).labelsHidden().fixedSize()
                Spacer()
                if tab == .saved {
                    Button { editing = FactDraft() } label: { Label("Add fact", systemImage: "plus") }
                        .buttonStyle(.borderedProminent).disabled(!valid || page == nil)
                }
            }.padding(16)
            if tab == .saved {
                HStack(spacing: 8) {
                    Image(systemName: "magnifyingglass").foregroundStyle(FlightDeck.muted)
                    TextField("Search facts", text: Binding(get: { search }, set: updateSearch))
                        .textFieldStyle(.plain)
                    if !search.isEmpty {
                        Button { updateSearch("") } label: { Image(systemName: "xmark.circle.fill") }
                            .iconControl("Clear search")
                    }
                }.padding(10).background(FlightDeck.field, in: RoundedRectangle(cornerRadius: 8))
                    .padding(.horizontal, 16)
            }
            if let page {
                Text(guidance(page)).font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                    .fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading).padding(16)
                if page.items.isEmpty {
                    VStack(spacing: 10) {
                        Image(systemName: tab == .draft ? "text.magnifyingglass" : "brain")
                            .font(FlightDeck.TypeScale.brand).foregroundStyle(FlightDeck.muted)
                        Text(emptyTitle(page)).font(FlightDeck.TypeScale.heading)
                    }.frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 0) {
                            ForEach(page.items) { fact in
                                factRow(fact, owned: page.owner == fact.workspace)
                                Hairline()
                            }
                        }.padding(.horizontal, 16)
                    }.id(reload)
                }
            } else if failure == nil {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                Spacer()
            }
            Hairline()
            HStack {
                if let failure {
                    Text(failure).foregroundStyle(FlightDeck.warning)
                } else if let notice {
                    Text(notice).foregroundStyle(FlightDeck.success)
                } else if let page, !page.items.isEmpty {
                    Text(page.items.count == 1 ? "1 fact" : "\(page.items.count) facts")
                }
                Spacer()
                if tab == .saved && (offset > 0 || page?.more == true) {
                    Button("Previous") { offset = max(0, offset - 32) }.disabled(offset == 0)
                    Button("Next") { offset += 32 }.disabled(page?.more != true)
                }
            }.font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                .padding(.horizontal, 16).frame(minHeight: 40)
        }
        .frame(width: min(720, (NSScreen.main?.visibleFrame.width ?? 820) - 70),
               height: min(520, (NSScreen.main?.visibleFrame.height ?? 680) - 110))
        .foregroundStyle(FlightDeck.text).background(FlightDeck.background)
        .disabled(saving).interactiveDismissDisabled(saving)
        .task(id: lookup) { await load(lookup) }
        .onChange(of: tab) { _, _ in
            notice = nil
            offset = 0
        }
        .sheet(item: $editing) { draft in
            FactEditor(draft: draft, scope: scope, enabled: page?.retrieve != 0) { change in
                try await apply(change)
            }
        }
        .alert("Forget this fact?", isPresented: Binding(get: { forgetting != nil },
            set: { if !$0 { forgetting = nil } }), presenting: forgetting) { fact in
            Button("Cancel", role: .cancel) {}
            Button("Forget", role: .destructive) {
                saving = true
                Task {
                    defer { saving = false }
                    do { try await apply(.forget(fact)) }
                    catch { failure = error.localizedDescription }
                }
            }
        } message: { fact in
            Text("“\(fact.text.prefix(120))”\n\nRexy will stop retrieving this fact and remove its sharing grants. Previous messages and requests keep their copies.")
        }
    }

    private func updateSearch(_ value: String) {
        notice = nil
        offset = 0
        search = value
    }

    private func guidance(_ page: FactPage) -> String {
        switch tab {
        case .last:
            return "Facts included in this chat’s last request stay here even if you edit or forget them."
        case .draft:
            if page.retrieve == 0 { return "Memory retrieval is off for this connection." }
            return "Matches for the current draft stay local until you send. The final request may include fewer facts if space is limited."
        case .saved:
            let policy = page.retrieve == 0 ? "Memory retrieval is off." :
                "Rexy may send up to \(page.retrieve) matching facts with each message in \(model.hasProject ? "this project" : "chats without a project")."
            return policy + (page.capture ? " Messages starting with “Remember:” are saved automatically." : "")
        }
    }

    private func emptyTitle(_ page: FactPage) -> String {
        switch tab {
        case .saved: return search.isEmpty ? "No saved facts" : "No matching facts"
        case .draft: return model.outgoingText.isEmpty ? "Write a message to preview matches" : "No matching facts"
        case .last: return page.request == nil ? "No requests in this chat" : "No facts included"
        }
    }

    private func factRow(_ fact: RememberedFact, owned: Bool) -> some View {
        HStack(alignment: .top, spacing: 12) {
            VStack(alignment: .leading, spacing: 6) {
                Text(verbatim: fact.text).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                    .lineSpacing(3)
                let date = Date(timeIntervalSince1970: Double(fact.updatedAtMs) / 1000)
                let origin = !owned ? "Shared · Read only" : fact.origin == "user" ? "Saved manually" : "From chat"
                Text("\(origin) · \(date.formatted(date: .abbreviated, time: .shortened)) · Version \(fact.revision)")
                    .foregroundStyle(FlightDeck.muted).font(FlightDeck.TypeScale.caption)
            }.frame(maxWidth: .infinity, alignment: .leading)
            if tab == .saved && owned {
                Button("Edit") { editing = FactDraft(original: fact) }.buttonStyle(ControlStyle())
                Button("Forget…") { forgetting = fact }.buttonStyle(ControlStyle())
            }
        }.padding(.vertical, 12)
    }

    private func load(_ lookup: Lookup) async {
        page = nil
        failure = nil
        do {
            guard valid else { throw ClientError("Reopen Memory in the active chat.") }
            let query: FactQuery
            switch lookup.tab {
            case .saved:
                if !lookup.query.isEmpty { try await Task.sleep(for: .milliseconds(160)) }
                query = .saved(lookup.query, offset: lookup.offset)
            case .draft: query = .preview(model.outgoingText)
            case .last: query = .last
            }
            let result = try await server.facts(query, in: chat.id)
            guard !Task.isCancelled, valid else { return }
            if lookup.offset > 0 && result.items.isEmpty { offset = 0; return }
            page = result
        } catch {
            if !Task.isCancelled { failure = error.localizedDescription }
        }
    }

    private func apply(_ change: FactChange) async throws {
        guard valid else { throw ClientError("Reopen Memory in the active chat.") }
        try await server.changeFact(change, in: chat.id)
        search = ""
        offset = 0
        reload = UUID()
        switch change {
        case .add: notice = "Fact saved"
        case .edit: notice = "Fact updated"
        case .forget: notice = "Fact forgotten"
        }
    }
}

struct FactDraft: Identifiable {
    let id = UUID()
    var original: RememberedFact?
    var text = ""

    init(original: RememberedFact? = nil) {
        self.original = original
        text = original?.text ?? ""
    }

    var content: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }
    var valid: Bool {
        !content.isEmpty && content.utf8.count <= 4096 && !content.contains("\0") && content != original?.text
    }
}

private struct FactEditor: View {
    @Environment(\.dismiss) private var dismiss
    @State var draft: FactDraft
    let scope: String
    let enabled: Bool
    let save: (FactChange) async throws -> Void
    @FocusState private var focused: Bool
    @State private var saving = false
    @State private var failure: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(draft.original == nil ? "Add fact" : "Edit fact").font(FlightDeck.TypeScale.title)
            Text(verbatim: scope).foregroundStyle(FlightDeck.muted).lineLimit(1).truncationMode(.middle)
            TextEditor(text: $draft.text).focused($focused).accessibilityLabel("Fact")
                .scrollContentBackground(.hidden).padding(10)
                .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: 8))
            if let failure {
                Text(failure).foregroundStyle(FlightDeck.warning)
            } else if draft.content.utf8.count > 4096 {
                Text("Shorten the fact to 4,096 bytes.").foregroundStyle(FlightDeck.warning)
            } else {
                Text(enabled ? "Matching facts may be sent to the model in future requests." : "Retrieval is off. This fact will stay saved locally.")
                    .foregroundStyle(FlightDeck.muted)
            }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Save") {
                    saving = true
                    let change = draft.original.map { FactChange.edit($0, draft.content) } ?? .add(draft.content)
                    Task {
                        defer { saving = false }
                        do { try await save(change); dismiss() }
                        catch { failure = error.localizedDescription }
                    }
                }.keyboardShortcut(.defaultAction).disabled(!draft.valid)
            }
        }
        .padding(20).frame(width: 460, height: 300).disabled(saving)
        .foregroundStyle(FlightDeck.text).background(FlightDeck.background)
        .interactiveDismissDisabled(saving || draft.text != (draft.original?.text ?? ""))
        .onAppear { focused = true }
    }
}
