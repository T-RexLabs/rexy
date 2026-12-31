import SwiftUI
import RexyClient

extension DesktopModel {
    // Only destinations that open a tab belong here. File attachment and
    // changing the conversation's project stay with the composer.
    var workspaceTools: [DesktopCommand] {
        let tools: [DesktopCommand] = [.browser, .terminal, .chatFiles, .appWindow, .files, .preview, .changes, .quickOpen, .findInProject, .reopen]
        return tools.filter { $0.info(self).enabled }
    }
}

// New Tab is transient. Restore the original caret only in the same workspace.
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
    @EnvironmentObject private var model: DesktopModel
    @State private var query = ""
    @State private var index = 0
    @FocusState private var focused: Bool

    enum Destination: Hashable {
        case tool(DesktopCommand), tab(UUID), address(URL)
    }

    static func address(_ query: String) -> URL? {
        guard !query.contains(where: \.isWhitespace),
              let url = BrowserModel.destination(query), let host = url.host,
              query.contains("://") || host.contains(".") || host == "localhost" || host == "[::1]" else { return nil }
        return url
    }

    private func open(_ item: Destination) {
        guard model.workspacePicker?.id == picker.id else { return }
        model.workspacePicker = nil
        switch item {
        case .tool(let command):
            if model.tabs.items.isEmpty { model.layout = .chat }
            picker.finish(command, in: model)
        case .tab(let id):
            if let tab = model.tabs.items.first(where: { $0.id == id }) { model.tabs.select(tab) }
        case .address(let url):
            model.tabs.newBrowser(url)
        }
    }

    private func label(_ command: DesktopCommand) -> (String, String) {
        switch command {
        case .browser: ("Browser", "Open and annotate a page")
        case .terminal: ("Terminal", "Run a local shell")
        case .chatFiles: ("Chat files", "Reuse attachments")
        case .appWindow: ("App Window", "Inspect a Mac app")
        case .files: ("Project files", "Browse your folder")
        case .preview: ("Project preview", "Open the local site")
        case .changes: ("Changes", model.review.pending > 0 ? "\(model.review.pending) pending" : "Review edits")
        default: (command.info(model).title, command.info(model).keys ?? "")
        }
    }

    var body: some View {
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let commands = model.workspaceTools.filter {
            let info = $0.info(model)
            let (title, hint) = label($0)
            return term.isEmpty || [title, hint, info.keywords, info.title].contains { $0.localizedCaseInsensitiveContains(term) }
        }
        let tools = commands.filter { ![.quickOpen, .findInProject, .reopen, .changes].contains($0) }
        let actions = commands.filter { !tools.contains($0) }
        let tabs = model.tabs.items.filter { term.isEmpty || model.tabs.title(for: $0).localizedCaseInsensitiveContains(term) }
        // A matching filename (for example main.swift) must not trigger a network request.
        let url = tabs.isEmpty ? Self.address(term) : nil
        let entries = (url.map { [Destination.address($0)] } ?? []) + (tools + actions).map(Destination.tool) + tabs.map { .tab($0.id) }
        let choice = entries.indices.contains(index) ? entries[index] : entries.first

        ScrollViewReader { reader in
            VStack(alignment: .leading, spacing: 18) {
                HStack(spacing: 9) {
                    Image(systemName: "magnifyingglass").foregroundStyle(FlightDeck.muted)
                    TextField("Find a tool or enter an address", text: $query, prompt: Text("Find a tool, tab or address").foregroundColor(FlightDeck.muted))
                        .textFieldStyle(.plain)
                        .focused($focused)
                        .onKeyPress(keys: ListNavigation.keys) { key in
                            guard let action = ListNavigation.action(key.key, modifiers: key.modifiers),
                                  let editor = NSApp.keyWindow?.firstResponder as? NSTextView,
                                  !editor.hasMarkedText(), let choice else { return .ignored }
                            if action == .return { open(choice) }
                            else { index = (index + (action == .upArrow ? -1 : 1) + entries.count) % entries.count }
                            return .handled
                        }
                    if !query.isEmpty {
                        Button { query = ""; focused = true } label: { Image(systemName: "xmark.circle.fill") }
                            .iconControl("Clear search")
                    }
                }
                .padding(.horizontal, 12).frame(height: 40)
                .background(FlightDeck.background, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
                .overlay(RoundedRectangle(cornerRadius: FlightDeck.Radius.row).strokeBorder(focused ? FlightDeck.muted : FlightDeck.rule))
                ScrollView {
                    VStack(alignment: .leading, spacing: 6) {
                        if let url { row(.address(url), choice, "globe", url.absoluteString, "Open") }
                        if !tools.isEmpty {
                            section("Open")
                            LazyVGrid(columns: [GridItem(.adaptive(minimum: 198), spacing: 10)], spacing: 10) {
                                ForEach(tools) { tool in
                                    let (title, detail) = label(tool)
                                    row(.tool(tool), choice, tool.info(model).symbol, title, detail, tile: true)
                                }
                            }
                        }
                        if !actions.isEmpty {
                            section("Shortcuts").padding(.top, 12)
                            ForEach(actions) { tool in
                                let (title, detail) = label(tool)
                                row(.tool(tool), choice, tool.info(model).symbol, title, detail)
                            }
                        }
                        if !tabs.isEmpty {
                            section("Open tabs").padding(.top, 12)
                            ForEach(tabs) { tab in
                                row(.tab(tab.id), choice, tab.symbol, model.tabs.title(for: tab), "")
                            }
                        }
                        if entries.isEmpty { Text("No matching tools or tabs").foregroundStyle(FlightDeck.muted) }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .padding(22).frame(maxWidth: 620)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .onChange(of: query) { index = 0 }
            .onChange(of: choice) { if let choice { reader.scrollTo(choice) } }
            .onExitCommand { model.cancelWorkspacePicker() }
            .task { await Task.yield(); focused = true }
        }
    }

    private func section(_ text: String) -> some View {
        Text(text).font(FlightDeck.TypeScale.secondary.weight(.medium)).foregroundStyle(FlightDeck.muted)
    }

    private func row(_ value: Destination, _ choice: Destination?, _ icon: String,
                     _ title: String, _ detail: String, tile: Bool = false) -> some View {
        let active = focused && choice == value
        return Button { open(value) } label: {
            VStack(alignment: .leading, spacing: 7) {
                HStack(spacing: 8) {
                    Image(systemName: icon).foregroundStyle(active ? FlightDeck.accent : FlightDeck.muted).frame(width: 18)
                    Text(verbatim: title).font(tile ? FlightDeck.TypeScale.label : FlightDeck.TypeScale.interface)
                        .lineLimit(1).truncationMode(.middle)
                    Spacer(minLength: 0)
                    if !tile { section(detail) }
                }
                if tile { section(detail).lineLimit(2).fixedSize(horizontal: false, vertical: true) }
            }
            .padding(.horizontal, 12).frame(maxWidth: .infinity, minHeight: tile ? 76 : 34, alignment: .leading)
            .background(active ? FlightDeck.active : tile ? FlightDeck.panel : .clear,
                        in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            .contentShape(Rectangle())
        }
        .buttonStyle(ControlStyle()).id(value)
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
        let destinations = model.projectMatches("", excluding: origin)
        if destinations.count > 6, let chat = source ?? model.activeChat {
            Button("Find project…") {
                model.presentSearch(.projects(ProjectMove(chat: chat, background: source != nil, showFiles: showFiles)))
            }
        }
        ForEach(destinations.prefix(6), id: \.path) { url in
            Button(model.projectLabel(url)) { move(to: url) }.help(url.path)
        }
        Divider()
        Button("Move to Folder…") { model.pickProject(move: true, showFiles: showFiles, source: source) }
        Button("Move to New Project…") {
            model.pickProject(create: true, move: true, showFiles: showFiles, source: source)
        }
    }
}
