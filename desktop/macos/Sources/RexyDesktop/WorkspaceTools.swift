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
        ProjectFilesCommand()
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

struct ProjectFilesCommand: View {
    @EnvironmentObject private var model: DesktopModel

    var body: some View {
        if model.hasProject {
            Button("Project Files", systemImage: "folder") { model.browseProjectFiles() }
        } else {
            Menu("Project Files", systemImage: "folder") {
                Button("Attach Files to Message…", systemImage: "paperclip") { model.pickAttachments() }
                Divider()
                Section("Move Chat to Project") { ProjectChoices(showFiles: true) }
            }
            .disabled(model.busy || model.sessionID == nil || model.editingWebNote)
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
    var showFiles = false

    private func move(to url: URL) {
        if let source { model.moveBackground(source, to: url) }
        else { model.moveConversation(to: url, showFiles: showFiles) }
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
        Button("Move to Folder…") { model.pickProject(move: true, showFiles: showFiles, source: source) }
        Button("Move to New Project…") {
            model.pickProject(create: true, move: true, showFiles: showFiles, source: source)
        }
    }
}
