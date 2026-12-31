import SwiftUI
import RexyClient

enum LibrarySwitch {
    case ask(LibraryDiscussion, Annotation? = nil)
    case close
}

/// A discussion belongs to one real chat. Reading another page cannot change its source set.
struct LibraryDiscussion {
    let original: SidebarChat
    let chat: SidebarChat
    let group: UUID?
    let sources: Set<String>?
    let page: String?
    var hidden = false

    func configure(in defaults: UserDefaults, key: String) {
        guard let group else { return }
        if let sources { defaults.set(Array(sources), forKey: key + ".selection") }
        defaults.set(true, forKey: key + ".semantic")
        defaults.set([group.uuidString], forKey: key)
    }

    func title(in scope: LibraryScope) -> String {
        guard let sources else { return "Entire base · " + scope.group.name }
        guard let page else { return "\(sources.count) selected" }
        if sources.count == 1 {
            return scope.members.first { sources.contains($0.digest) }?.name ?? page
        }
        return "\(page) and subpages · \(sources.count)"
    }

    func items(in scope: LibraryScope) -> [LibraryItem] {
        guard scope.group.id == group else { return [] }
        return scope.members.filter { scope.available.contains($0.digest) && sources?.contains($0.digest) != false }
    }
}

struct LibraryDiscussionPane: View {
    @EnvironmentObject private var model: DesktopModel
    let discussion: LibraryDiscussion
    let scope: LibraryScope?
    let headerHeight: CGFloat
    let open: (LibraryItem) -> Void
    @State private var inspecting = false

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                Image(systemName: "bubble.left").foregroundStyle(FlightDeck.accent)
                Text("Rexy").font(FlightDeck.TypeScale.heading)
                Spacer()
                Button { model.libraryDiscussion?.hidden = true } label: {
                    Image(systemName: "minus")
                }.iconControl("Hide discussion")
                Button { model.showingLibrary = false } label: {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                }.iconControl("Open in full chat").disabled(model.libraryEditing)
                Button(action: model.closeDiscussion) {
                    Image(systemName: "xmark")
                }.iconControl("Close discussion and restore previous chat")
                    .disabled(model.busy || model.libraryEditing || model.disconnected)
            }
            .buttonStyle(ControlStyle()).padding(.horizontal, 16).frame(height: headerHeight)
            Hairline()
            if discussion.group == nil {
                Label("Attachment only", systemImage: "paperclip")
                    .foregroundStyle(FlightDeck.muted).padding(.vertical, 10)
                    .help("This discussion has no access to a knowledge base.")
            } else if let scope, model.knowledge.chat == discussion.chat {
                Button { inspecting.toggle() } label: {
                    HStack {
                        Image(systemName: discussion.sources == nil ? "books.vertical" : "doc.text")
                        Text(verbatim: discussion.title(in: scope)).lineLimit(1).truncationMode(.middle)
                        Image(systemName: "chevron.down").imageScale(.small)
                    }
                }
                .buttonStyle(ControlStyle(size: .compact))
                .help("Inspect discussion sources")
                .popover(isPresented: $inspecting) { sources(scope) }
                .padding(.vertical, 8).padding(.horizontal, 14)
                .frame(maxWidth: .infinity, alignment: .leading).background(FlightDeck.panel)
            } else {
                Text("Library sources unavailable. No excerpts will be sent.")
                    .foregroundStyle(FlightDeck.warning).padding(10)
            }
            ConversationView(headerHeight: headerHeight, headerInset: 0, inLibrary: true)
        }
        .font(FlightDeck.TypeScale.secondary)
        .foregroundStyle(FlightDeck.text)
        .background(FlightDeck.background)
    }

    private func sources(_ scope: LibraryScope) -> some View {
        let items = discussion.items(in: scope)
        return VStack(alignment: .leading, spacing: 10) {
            Text(verbatim: scope.group.name).font(FlightDeck.TypeScale.heading)
            Text("Opening a page keeps this chat’s sources. Use Ask to start a different discussion.")
                .fixedSize(horizontal: false, vertical: true).foregroundStyle(FlightDeck.muted)
            if let ids = discussion.sources, items.count < ids.count {
                Text("\(ids.count - items.count) unavailable").foregroundStyle(FlightDeck.warning)
            }
            if items.isEmpty {
                Text("No text sources available.")
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 4) {
                        ForEach(items) { item in
                            Button {
                                inspecting = false
                                open(item)
                            } label: {
                                HStack {
                                    Text(verbatim: item.name).lineLimit(2)
                                    Spacer()
                                    if model.knowledge.excluded.contains(item.digest) {
                                        Text("Excluded").foregroundStyle(FlightDeck.muted)
                                    }
                                    Image(systemName: "arrow.up.right")
                                }.contentShape(Rectangle())
                            }.buttonStyle(ControlStyle()).disabled(model.libraryEditing)
                        }
                    }
                }.frame(height: min(250, CGFloat(items.count) * 36))
            }
        }.padding(16).frame(width: 320).background(FlightDeck.field)
    }
}
