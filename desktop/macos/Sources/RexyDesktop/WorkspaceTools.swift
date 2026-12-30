import SwiftUI
import RexyClient

struct WorkspaceTools: View {
    @EnvironmentObject private var model: DesktopModel

    var body: some View {
        if let preview = model.previewURL {
            CommandButton(model: model, command: .preview, label: "Open Preview · " + (preview.host ?? preview.absoluteString))
                .help(preview.absoluteString)
        }
        CommandButton(model: model, command: .browser, label: "Browser")
        ProjectFilesCommand()
        if model.hasProject {
            CommandButton(model: model, command: .quickOpen)
            CommandButton(model: model, command: .findInProject)
            CommandButton(model: model, command: .openFile)
        }
        CommandButton(model: model, command: .appWindow, label: "App Window")
        if model.hasProject { CommandButton(model: model, command: .changes, label: "Changes") }
        if model.hasMessageContext {
            CommandButton(model: model, command: .reviewContext, label: "Message Context")
        }
    }
}

struct ProjectFilesCommand: View {
    @EnvironmentObject private var model: DesktopModel

    var body: some View {
        if model.hasProject {
            CommandButton(model: model, command: .files)
        } else {
            Menu("Project Files", systemImage: "folder") {
                CommandButton(model: model, command: .attach)
                Divider()
                Section("Move Chat to Project") { ProjectChoices(showFiles: true) }
            }
            .disabled(model.busy || model.sessionID == nil || model.editingWebNote)
        }
    }
}

struct SidebarChat: Hashable {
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
