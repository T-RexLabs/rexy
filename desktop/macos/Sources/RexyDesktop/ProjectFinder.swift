import SwiftUI

struct ProjectMove: Hashable {
    let chat: SidebarChat
    let background: Bool
    let showFiles: Bool
}

extension DesktopModel {
    func projectMatches(_ query: String, excluding origin: URL?) -> [URL] {
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let chats = chatsURL
        return sortedProjects.filter { url in
            guard url != origin, url.path != chats?.path else { return false }
            return term.isEmpty || projectLabel(url).localizedStandardContains(term) ||
                url.path.localizedStandardContains(term)
        }
    }

    func chooseProject(_ url: URL, move: ProjectMove?) {
        guard !busy, !libraryEditing, recent.contains(url), !isChats(url) else { return }
        if let move {
            if move.background {
                moveBackground(move.chat, to: url)
            } else if activeChat == move.chat {
                moveConversation(to: url, showFiles: move.showFiles)
            }
        } else {
            showingLibrary = false
            revealConversation()
            if url != root { openUsingConnection(url) }
        }
    }
}

struct ProjectFinder: View {
    @EnvironmentObject private var model: DesktopModel
    @FocusState private var focused: Bool
    @State private var query = ""
    @State private var selection: URL?
    let move: ProjectMove?
    let open: (URL) -> Void

    var body: some View {
        let matches = model.projectMatches(query, excluding: move?.chat.url)
        let index = matches.firstIndex { $0 == selection } ?? 0
        let current = matches.indices.contains(index) ? matches[index] : nil
        VStack(spacing: 0) {
            SearchField(prompt: move == nil ? "Find a project" : "Move conversation to…",
                        icon: "folder", query: $query, focused: $focused) { key in
                if key == .return {
                    if let current, !model.busy { open(current) }
                } else {
                    let next = index + (key == .downArrow ? 1 : -1)
                    if matches.indices.contains(next) { selection = matches[next] }
                }
            }
            Hairline()
            if matches.isEmpty {
                ContentUnavailableView("No matching projects", systemImage: "folder",
                                       description: Text("Try a different name or folder path."))
            } else {
                ScrollViewReader { reader in
                    ScrollView {
                        LazyVStack(spacing: 2) {
                            ForEach(matches, id: \.self) { url in
                                Button { open(url) } label: {
                                    HStack(spacing: FlightDeck.Spacing.row) {
                                        Image(systemName: model.projects[url.path]?.favorite == true ? "pin.fill" : "folder")
                                        VStack(alignment: .leading, spacing: FlightDeck.Spacing.tight) {
                                            Text(verbatim: model.projectLabel(url)).font(FlightDeck.TypeScale.label)
                                            Text(verbatim: url.path).font(FlightDeck.TypeScale.secondary)
                                                .foregroundStyle(FlightDeck.muted)
                                        }
                                        .lineLimit(1).truncationMode(.middle)
                                        Spacer()
                                        if url == model.root { Text("Current").foregroundStyle(FlightDeck.muted) }
                                    }
                                    .padding(FlightDeck.Spacing.row)
                                    .background(current == url ? FlightDeck.active : .clear,
                                                in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
                                }
                                .buttonStyle(ControlStyle())
                                .disabled(model.busy)
                                .accessibilityAddTraits(current == url ? .isSelected : [])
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
            SearchFooter(action: move == nil ? "Open" : "Move", hasResults: current != nil) {
                Text(move == nil ? "Open project" : "Move conversation to project")
            }
        }
        .onChange(of: query) { selection = nil }
    }
}
