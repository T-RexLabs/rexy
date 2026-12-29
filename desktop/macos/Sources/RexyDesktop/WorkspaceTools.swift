import SwiftUI
import RexyClient

struct WorkspaceTools: View {
    @EnvironmentObject private var model: DesktopModel

    var body: some View {
        if let preview = model.previewURL {
            Button("Open Preview · " + (preview.host ?? preview.absoluteString), systemImage: "play.rectangle") {
                model.follow(preview)
            }
            .help(preview.absoluteString)
        }
        Button("Browser", systemImage: "globe") { model.newBrowser() }
        Button("Files", systemImage: "folder") {
            if model.hasProject {
                model.revealWorkspace()
                model.tabs.show(.files(nil))
            } else {
                model.pickProject(move: true, showFiles: true)
            }
        }
        if model.hasProject { Button("Open File…") { model.chooseFile() } }
        Button("App Window", systemImage: "macwindow") {
            model.revealWorkspace()
            model.tabs.show(.app)
        }
        Button("Changes", systemImage: "arrow.triangle.branch") {
            if model.review.pending > 0 { model.showEdits() }
            else { model.showNotes() }
        }
    }
}

struct SidebarChat {
    let url: URL
    let id: String
    let connection: String
}

struct ProjectChoices: View {
    @EnvironmentObject private var model: DesktopModel
    var source: SidebarChat?

    private func move(to url: URL) {
        if let source { model.moveBackground(source, to: url) }
        else { model.moveConversation(to: url) }
    }

    var body: some View {
        let origin = source?.url ?? model.root
        if let origin, !model.isChats(origin), let chats = model.chatsURL {
            Button("Remove from Project") { move(to: chats) }
            Divider()
        }
        ForEach(model.sortedProjects.filter { !model.isChats($0) && $0 != origin }, id: \.path) { url in
            Button(model.projectLabel(url)) { move(to: url) }.help(url.path)
        }
        Divider()
        Button("Open Project…") { model.pickProject(move: true, source: source) }
        Button("New Project…") { model.pickProject(create: true, move: true, source: source) }
    }
}
