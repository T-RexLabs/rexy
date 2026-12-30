import SwiftUI
import RexyClient

extension DesktopModel {
    // Only destinations that open a tab belong here. File attachment and
    // changing the conversation's project stay with the composer.
    var workspaceTools: [DesktopCommand] {
        let tools: [DesktopCommand] = [.browser, .files, .terminal, .appWindow, .changes, .preview, .quickOpen, .reopen]
        return tools.filter { $0.info(self).enabled }
    }
}

// AppKit selects the entire previous field when a popover gives up focus.
// Capture the caret before presenting and open the destination after dismissal.
struct WorkspacePicker: Identifiable {
    let id = UUID()
    private let tab: UUID
    private let focus: SearchFocus?

    @MainActor
    init(_ tabs: WorkspaceTabs) {
        tab = tabs.active.id
        focus = SearchFocus()
    }

    @MainActor
    func finish(_ command: DesktopCommand?, in model: DesktopModel) {
        guard model.tabs.active.id == tab else { return }
        _ = focus?.restore()
        if let command { model.runCommand(command) }
    }
}

struct WorkspaceTools: View {
    let picker: WorkspacePicker
    @State private var choice: DesktopCommand?
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    @FocusState private var focused: DesktopCommand?
    @State private var hovered: DesktopCommand?

    var body: some View {
        let tools = model.workspaceTools
        VStack(alignment: .leading, spacing: 2) {
            ForEach(tools) { tool in
                if tool == .reopen { Hairline().padding(.vertical, 4) }
                row(tool)
            }
        }
        .padding(6)
        .frame(width: 236)
        .background(FlightDeck.field)
        .onAppear { focused = tools.first }
        .onDisappear {
            Task { @MainActor [choice] in
                await Task.yield()
                picker.finish(choice, in: model)
            }
        }
        .onExitCommand { dismiss() }
        .onKeyPress(keys: ListNavigation.keys) { press in
            guard let key = ListNavigation.action(press.key, modifiers: press.modifiers),
                  let current = hovered ?? focused, let index = tools.firstIndex(of: current) else {
                return .ignored
            }
            if key == .return {
                open(current)
                return .handled
            }
            let step = key == .upArrow ? -1 : 1
            hovered = nil
            focused = tools[(index + step + tools.count) % tools.count]
            return .handled
        }
    }

    private func open(_ tool: DesktopCommand) {
        choice = tool
        dismiss()
    }

    private func row(_ tool: DesktopCommand) -> some View {
        let info = tool.info(model)
        let selected = (hovered ?? focused) == tool
        return Button { open(tool) } label: {
            HStack(spacing: 10) {
                Image(systemName: info.symbol)
                    .frame(width: 18)
                    .foregroundStyle(selected ? FlightDeck.text : FlightDeck.muted)
                Text(title(tool, info: info)).lineLimit(1)
                Spacer(minLength: 4)
                if let keys = info.keys {
                    Text(keys).font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                        .accessibilityHidden(true)
                }
            }
            .font(FlightDeck.TypeScale.interface)
            .foregroundStyle(FlightDeck.text)
            .padding(.horizontal, 10)
            .frame(height: 32)
            .background(selected ? FlightDeck.active : .clear, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .focusable()
        .focused($focused, equals: tool)
        .focusEffectDisabled()
        .onHover { inside in
            if inside { hovered = tool }
            else if hovered == tool { hovered = nil }
        }
    }

    private func title(_ tool: DesktopCommand, info: DesktopCommand.Info) -> String {
        switch tool {
        case .browser: "Browser"
        case .appWindow: "App Window"
        case .terminal: "Terminal"
        case .changes: model.review.pending > 0 ? "Changes (\(model.review.pending))" : "Changes"
        case .preview: "Project Preview"
        case .reopen: "Reopen Closed Tab"
        default: info.title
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
