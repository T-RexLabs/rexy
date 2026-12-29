import SwiftUI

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

struct ProjectChoices: View {
    @EnvironmentObject private var model: DesktopModel

    var body: some View {
        if model.hasProject {
            Button("Remove from Project") { model.moveToChats() }
            Divider()
        }
        ForEach(model.sortedProjects.filter { !model.isChats($0) && $0 != model.root }, id: \.path) { url in
            Button(model.projectLabel(url)) { model.moveConversation(to: url) }
                .help(url.path)
        }
        Divider()
        Button("Open Project…") { model.pickProject(move: true) }
        Button("New Project…") { model.pickProject(create: true, move: true) }
    }
}
