import RexyClient
import SwiftUI

enum SearchMode: Hashable, Identifiable {
    case commands, files, projectText
    case commandQuery(String)
    case projects(ProjectMove?)
    var id: Self { self }
}

// Stable identifiers are the only command history we store. Resolve labels,
// availability and targets from the live window, including on invocation.
enum DesktopCommand: String, CaseIterable, Identifiable {
    case palette, search, library, collections, memory, projectNotes, newChat, rename, move, attach, goal, plan, compose
    case reconnect, resume, retry, pause
    case openProject, findProject, newProject, provider, offline, configuration, files, quickOpen, findInProject, openFile, find, revealFile
    case chatFiles, attachReference, reviewContext, copyContext
    case changes, preview, browser, address, annotate, interact, reload, phone, desktop
    case terminal, terminalLines, terminalScreen, appWindow, sidebar, workspace, expand, reopen, close, next, previous

    var id: String { rawValue }

    enum Group: String, CaseIterable {
        case chat = "Conversation"
        case project = "Project"
        case workspace = "Workspace"
        case browser = "Browser"
    }

    struct Info {
        let group: Group
        let title: String
        let symbol: String
        let keywords: String
        let shortcut: KeyboardShortcut?
        let enabled: Bool

        init(_ group: Group, _ title: String, _ symbol: String, _ keywords: String = "",
             _ shortcut: KeyboardShortcut? = nil, enabled: Bool = true) {
            self.group = group
            self.title = title
            self.symbol = symbol
            self.keywords = keywords
            self.shortcut = shortcut
            self.enabled = enabled
        }

        var keys: String? {
            guard let shortcut else { return nil }
            let modifiers = shortcut.modifiers
            return (modifiers.contains(.control) ? "⌃" : "") +
                (modifiers.contains(.option) ? "⌥" : "") +
                (modifiers.contains(.shift) ? "⇧" : "") +
                (modifiers.contains(.command) ? "⌘" : "") +
                (shortcut.key == .tab ? "⇥" : String(shortcut.key.character).uppercased())
        }
    }

    @MainActor
    func info(_ model: DesktopModel) -> Info {
        let ready = !model.busy
        let chat = ready && model.sessionID != nil && !model.editingWebNote
        var project: Bool { ready && model.hasProject }
        let work = ready && model.sessionID != nil && !model.disconnected && !model.stopping
        let page = model.commandBrowser
        let loaded = page?.pageLoaded == true && page?.loading == false
        let shift: EventModifiers = [.shift, .command]
        switch self {
        case .palette: return Info(.workspace, "Command Palette", "command", "", .init("p", modifiers: shift))
        case .memory:
            return Info(.chat, "Manage Memory", "brain", "remembered facts personal project forget context",
                        enabled: chat && !model.disconnected && model.workspace != nil)
        case .projectNotes:
            return Info(.project, "Project Notes", "doc.text", "knowledge markdown collections",
                        enabled: project && chat && !model.disconnected)
        case .collections: return Info(.chat, "Knowledge Bases", "books.vertical", "library sources retrieval", enabled: ready)
        case .library: return Info(.chat, "Library", "books.vertical", "saved references diagrams images attachments", enabled: ready)
        case .search: return Info(.chat, "Search Conversations", "magnifyingglass", "find chat history drafts", .init("k"))
        case .newChat: return Info(.chat, "New Conversation", "square.and.pencil", "new chat", .init("n"), enabled: ready)
        case .rename: return Info(.chat, "Rename Conversation…", "pencil", "change chat title", enabled: chat && !model.disconnected)
        case .move:
            return Info(.chat, "Move Conversation to Folder…", "folder", "move chat to project",
                        enabled: chat && !model.generating && !model.paused && !model.disconnected)
        case .chatFiles: return Info(.workspace, "Chat Files", "paperclip", "attachments shared excerpts", enabled: model.sessionID != nil)
        case .attach: return Info(.chat, "Attach Files to Message…", "paperclip", "add upload", enabled: chat)
        case .attachReference:
            return Info(.project, "Attach File Reference", "paperclip", "add path current file context",
                        enabled: chat && project && model.commandFile != nil && !model.currentFileAttached)
        case .copyContext:
            return Info(.chat, "Copy Context", "doc.on.doc", "session info diagnostics debug reference handoff",
                        enabled: model.activeChat != nil && !model.connecting)
        case .reviewContext:
            return Info(.chat, "Review Message Context", "list.bullet.rectangle",
                        "preview draft attachments annotations notes comments", .init("i", modifiers: shift),
                        enabled: chat && model.hasMessageContext && !model.review.showingDraft)
        case .goal:
            return Info(.chat, model.options.goal.isEmpty ? "Set Chat Goal…" : "Edit Chat Goal…",
                        "target", "conversation objective", enabled: chat)
        case .plan:
            return Info(.chat, model.options.plan ? "Remove Plan from Next Message" : "Plan Next Message",
                        "list.number", "request plan", enabled: chat)
        case .compose:
            let title = model.paused ? "Draft a Correction" : model.generating ? "Draft a Follow-up" : "Focus Message Box"
            return Info(.chat, title, "text.cursor", "composer input chat" + (model.generating || model.paused ? " steer queue redirect" : ""),
                        enabled: chat)
        case .reconnect: return Info(.chat, "Reconnect", "bolt", enabled: ready && model.disconnected)
        case .resume: return Info(.chat, "Resume Request", "play", "continue", enabled: work && model.paused && model.providerFailure == nil)
        case .retry: return Info(.chat, "Retry Request", "arrow.clockwise", enabled: work && model.providerFailure != nil)
        case .pause: return Info(.chat, "Pause Request", "pause", "stop interrupt", enabled: work && model.generating)
        case .findProject: return Info(.project, "Find Project…", "folder", "switch recent folder",
                                       enabled: ready && !model.libraryEditing)
        case .openProject: return Info(.project, "Open Project…", "folder", "folder workspace", .init("o"), enabled: ready)
        case .newProject: return Info(.project, "New Project…", "folder.badge.plus", "create folder", enabled: ready)
        case .provider: return Info(.project, "Connect Provider…", "person.crop.circle", "account sign in api key model", enabled: model.canSwitchProvider)
        case .offline: return Info(.project, "Open Test Project Offline…", "folder", enabled: ready)
        case .configuration: return Info(.project, "Use Rexy Configuration…", "gearshape", enabled: ready)
        case .files: return Info(.project, "Project Files", "folder", "browse explorer tree", enabled: project)
        case .findInProject:
            return Info(.project, "Find in Project…", "text.magnifyingglass", "search text contents across files source",
                        .init("f", modifiers: shift), enabled: project && !model.editingWebNote)
        case .quickOpen:
            return Info(.project, "Quick Open…", "doc.text.magnifyingglass", "find file search path jump to line",
                        .init("p"), enabled: project && !model.editingWebNote)
        case .openFile: return Info(.project, "Open File…", "doc", "choose", .init("o", modifiers: shift), enabled: project)
        case .find:
            if let shell = model.tabs.activeTerminal, model.layout != .chat, model.workspacePicker == nil,
               !model.showingLibrary && !model.showingSearch {
                return Info(.workspace, "Find in Terminal", "magnifyingglass", "search output scrollback",
                            .init("f"), enabled: shell.frozen == nil && !model.connecting)
            }
            return Info(.project, "Find in File", "magnifyingglass", "search text", .init("f"), enabled: model.commandFile != nil)
        case .revealFile: return Info(.project, "Reveal File in Finder", "folder", "show", enabled: model.commandFile != nil)
        case .changes:
            return Info(.workspace, model.review.pending > 0 ? "Review Changes" : "Show Changes",
                        "arrow.triangle.branch", "diff proposal review edits", enabled: model.hasProject && !model.editingWebNote &&
                            (model.review.pending == 0 || !model.disconnected))
        case .preview: return Info(.browser, "Open Project Preview", "play.rectangle", "website localhost",
                                   enabled: model.previewURL != nil && !model.editingWebNote)
        case .browser: return Info(.browser, "New Browser Tab", "globe", "open web page", .init("t"))
        case .address: return Info(.browser, "Focus Address Bar", "link", "url navigate", .init("l"), enabled: !model.editingWebNote)
        case .annotate:
            return Info(.browser, page?.picking == true ? "Exit Annotation Mode" : "Annotate Page",
                        "cursorarrow", "select element comment", enabled: loaded)
        case .interact:
            return Info(.browser, page?.interacting == true ? "Resume Annotations" : "Interact with Page",
                        "hand.point.up.left", "pause browse scroll", enabled: loaded && page?.picking == true && page?.noteEditor == nil && page?.reselection == nil)
        case .reload: return Info(.browser, "Reload Page", "arrow.clockwise", "refresh browser", enabled: loaded)
        case .phone: return Info(.browser, "Phone Viewport", "iphone", "mobile responsive", enabled: loaded && page?.width != .phone)
        case .desktop: return Info(.browser, "Desktop Viewport", "desktopcomputer", "full width", enabled: loaded && page?.width != .desktop)
        case .terminal:
            return Info(.workspace, "New Terminal Tab", "terminal", "shell command line",
                        enabled: TerminalSession.available && !model.connecting && !model.editingWebNote)
        case .terminalLines:
            let frozen = model.tabs.activeTerminal?.frozen != nil
            return Info(.workspace, frozen ? "Back to Live Terminal" : "Annotate Terminal Lines",
                        "bubble.left", "freeze select output shell",
                        enabled: chat && model.layout != .chat && model.workspacePicker == nil && model.tabs.activeTerminal != nil)
        case .terminalScreen:
            return Info(.workspace, "Attach Terminal Screen", "text.badge.plus", "output snapshot shell",
                        enabled: chat && model.layout != .chat && model.workspacePicker == nil && model.tabs.activeTerminal != nil && model.tabs.activeTerminal?.frozen == nil)
        case .appWindow: return Info(.workspace, "Open App Window", "macwindow", "window capture", .init("a", modifiers: shift))
        case .sidebar:
            return Info(.workspace, model.showsSidebar ? "Hide Sidebar" : "Show Sidebar", "sidebar.left",
                        "toggle navigation", .init("s", modifiers: [.control, .command]))
        case .workspace:
            let open = model.tabs.items.isEmpty ? "Open in Workspace…" : "Show Workspace"
            return Info(.workspace, model.layout == .chat ? open : "Hide Workspace", "sidebar.right",
                        "toggle panel tools", .init("b", modifiers: [.option, .command]))
        case .expand:
            return Info(.workspace, model.layout == .workspace ? "Restore Panels" : "Expand Workspace",
                        "arrow.up.left.and.arrow.down.right", "focus maximize", enabled: model.layout != .chat && !model.tabs.items.isEmpty)
        case .reopen: return Info(.workspace, "Reopen Closed Tab", "arrow.uturn.backward", "restore tab",
                                  .init("t", modifiers: shift), enabled: model.tabs.canReopen)
        case .close: return Info(.workspace, "Close Workspace Tab", "xmark", "", .init("w", modifiers: shift),
                                 enabled: model.layout != .chat && (!model.tabs.items.isEmpty || model.workspacePicker != nil) && !model.editingWebNote)
        case .next: return Info(.workspace, "Next Tab", "chevron.right", "", .init(.tab, modifiers: .control),
                                enabled: model.tabs.items.count > 1)
        case .previous: return Info(.workspace, "Previous Tab", "chevron.left", "", .init(.tab, modifiers: [.control, .shift]),
                                    enabled: model.tabs.items.count > 1)
        }
    }
}

extension DesktopModel {
    // Restore the picker or expand chat in the same layout pass. Shell
    // exits and group closes also reach finishWorkspaceClose via the observer.
    func requestClose(_ tab: WorkspaceTab) {
        guard tabs.items.contains(where: { $0.id == tab.id }) else { return }
        tabs.requestClose(tab)
        if tabs.items.isEmpty { finishWorkspaceClose() }
    }

    func finishWorkspaceClose() {
        guard tabs.items.isEmpty, layout != .chat else { return }
        if tabs.returnToPicker {
            layout = .split
            if workspacePicker == nil { workspacePicker = WorkspacePicker(tabs) }
        } else {
            workspacePicker = nil
            layout = .chat
        }
    }

    var commandBrowser: BrowserModel? {
        guard workspacePicker == nil, layout != .chat, !tabs.items.isEmpty, case .browser(let browser) = tabs.active.content,
              browser.noteEditor == nil, browser.reselection == nil else { return nil }
        return browser
    }

    var commandFile: URL? {
        guard workspacePicker == nil, layout != .chat, case .files(let file) = tabs.active.content else { return nil }
        return file
    }

    func presentSearch(_ mode: SearchMode) {
        if searchMode == nil {
            DesktopTelemetry.interaction(.searchOpen)
            searchFocus = SearchFocus()
        }
        searchMode = mode
    }

    func runCommand(_ command: DesktopCommand, remember: Bool = false) {
        guard command.info(self).enabled else { return }
        let returningToLibrary = showingSearch && showingLibrary
        switch command {
        case .sidebar, .palette, .search, .findProject, .quickOpen, .findInProject: break
        default: leaveSearch()
        }
        if showingLibrary && !showingSearch {
            let chatCommands: Set<DesktopCommand> = [.pause, .resume, .retry, .reconnect, .compose, .plan, .goal, .attach, .reviewContext]
            let inDiscussion = libraryDiscussion != nil && chatCommands.contains(command)
            if inDiscussion && libraryDiscussion?.hidden == true { showDiscussion() }
            if libraryEditing && command != .sidebar && !inDiscussion { return }
            switch command {
            case .sidebar, .library, .collections, .projectNotes, .palette, .search, .findProject, .memory: break
            default: if !inDiscussion { showingLibrary = false }
            }
        }
        if remember { recordCommand(command) }
        switch command {
        case .palette: presentSearch(.commands)
        case .memory:
            libraryFocus = searchFocus ?? SearchFocus()
            factView = .saved
        case .projectNotes, .library, .collections:
            if libraryLocation.connection != connectionKey {
                libraryLocation = LibraryLocation(connection: connectionKey)
            }
            if command == .projectNotes { libraryLocation.open(.project) }
            if command == .library && ((showingLibrary && !returningToLibrary) || (libraryLocation.page == .project && !hasProject)) {
                libraryLocation.open(.all)
            }
            if command == .collections { libraryLocation.open(.bases) }
            showingLibrary = true
        case .search: showSearch()
        case .quickOpen: presentSearch(.files)
        case .findInProject: presentSearch(.projectText)
        case .newChat: newChat()
        case .rename: renameTitle = title; renameChat = activeChat
        case .move: pickProject(move: true)
        case .chatFiles: openChatFiles()
        case .attach: pickAttachments()
        case .attachReference:
            guard let file = commandFile, WorkspaceReference.isAvailable(file) else {
                error = "The open file is no longer available."
                return
            }
            _ = attachFiles([file], openTabs: false)
        case .copyContext: copyContext()
        case .reviewContext: showNotes()
        case .goal: editingGoal = true
        case .plan: revealConversation(); options.plan.toggle()
        case .compose:
            review.showingDraft = false
            revealConversation()
            composerRequest = UUID()
        case .reconnect: reconnect()
        case .resume, .retry: resumeGeneration()
        case .pause: pauseGeneration()
        case .findProject: presentSearch(.projects(nil))
        case .openProject: pickProject()
        case .newProject: pickProject(create: true)
        case .provider: setupProvider(for: root)
        case .offline: chooseProject(offline: true)
        case .configuration: chooseProject(offline: false)
        case .files: browseProjectFiles()
        case .openFile: chooseFile()
        case .find:
            if let session = tabs.activeTerminal { session.finding = true }
            findRequest = UUID()
        case .revealFile:
            if let file = commandFile { NSWorkspace.shared.activateFileViewerSelecting([file]) }
        case .changes: showChanges()
        case .preview:
            if let url = previewURL { follow(url) }
        case .browser: newBrowser()
        case .address:
            revealWorkspace()
            if case .browser = tabs.active.content, !tabs.items.isEmpty { tabs.focusAddress = UUID() }
            else { tabs.newBrowser() }
        case .annotate: commandBrowser?.picking.toggle()
        case .interact:
            if let browser = commandBrowser {
                if browser.interacting { browser.resumeAnnotations() }
                else { browser.interact() }
            }
        case .reload: commandBrowser?.reload()
        case .phone: commandBrowser?.width = .phone
        case .desktop: commandBrowser?.width = .desktop
        case .terminal:
            revealWorkspace()
            let folder = hasProject ? root.map(Workspace.projectRoot) : nil
            tabs.newTerminal(in: folder ?? FileManager.default.homeDirectoryForCurrentUser)
        case .terminalLines:
            if let session = tabs.activeTerminal {
                if session.frozen == nil { freezeTerminal(session) }
                else { session.frozen = nil }
            }
        case .terminalScreen: captureTerminal(selection: false)
        case .appWindow: revealWorkspace(); tabs.show(.app)
        case .sidebar: toggleSidebar()
        case .workspace: toggleWorkspace()
        case .expand: toggleWorkspaceFocus()
        case .reopen:
            if let issue = tabs.reopen() { error = issue }
            else { revealWorkspace() }
        case .close:
            if workspacePicker != nil { cancelWorkspacePicker() }
            else { requestClose(tabs.active) }
        case .next, .previous: revealWorkspace(); tabs.cycle(command == .next ? 1 : -1)
        }
    }
}

struct CommandButton: View {
    @ObservedObject var model: DesktopModel
    let command: DesktopCommand
    var label: String?
    var inMenuBar = false

    var body: some View {
        let info = command.info(model)
        Button { model.runCommand(command) } label: {
            if inMenuBar { Text(label ?? info.title) }
            else { Label(label ?? info.title, systemImage: info.symbol) }
        }
        .keyboardShortcut(inMenuBar ? info.shortcut : nil)
        .disabled(!info.enabled || (inMenuBar && model.searchMode != nil))
    }
}
