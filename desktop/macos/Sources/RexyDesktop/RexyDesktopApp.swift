import Darwin
import SwiftUI
import RexyClient

@main
struct RexyDesktopApp: App {
    @StateObject private var model = DesktopModel()

    init() {
        // A server crash must surface as a failed write, not kill the GUI via SIGPIPE.
        signal(SIGPIPE, SIG_IGN)
    }

    var body: some Scene {
        Window("Rexy", id: "workspace") {
            WorkspaceWindow()
                .environmentObject(model)
                .tint(FlightDeck.accent)
                .foregroundStyle(FlightDeck.text)
                .preferredColorScheme(.dark)
                .frame(minWidth: 970, minHeight: 580)
                #if REXY_SCREENSHOTS
                .task { await DesktopScreenshots.run(model) }
                #endif
        }
        .defaultSize(width: 1380, height: 860)
        .windowStyle(.hiddenTitleBar)
        .commands {
            CommandGroup(replacing: .newItem) {
                Button("Open Project Offline…") { model.chooseProject(offline: true) }
                    .keyboardShortcut("o")
                Button("Open with Provider…") { model.setupProvider(for: nil) }
                Button("Use Rexy Configuration…") { model.chooseProject(offline: false) }
                Divider()
                Button("New Conversation") { model.select(UUID().uuidString) }
                    .keyboardShortcut("n")
                    .disabled(model.root == nil || model.connecting || model.sending)
                Divider()
                Button("New Browser Tab") { model.newBrowser() }.keyboardShortcut("t")
                Button("Open File…") { model.chooseFile() }.keyboardShortcut("o", modifiers: [.command, .shift])
                Button("Close Workspace Tab") { model.tabs.close(model.tabs.active) }
                    .keyboardShortcut("w", modifiers: [.shift, .command])
                    .disabled(model.layout == .chat)
            }
            CommandMenu("Workspace") {
                Button("Search Conversations") { model.searchRequest = UUID() }.keyboardShortcut("k")
                Button("Toggle Workspace") { model.layout = model.layout == .chat ? .split : .chat }
                    .keyboardShortcut("b", modifiers: [.command, .option])
                Button("Focus Address Bar") {
                    model.revealWorkspace()
                    if case .browser = model.tabs.active.content {
                        model.tabs.focusAddress = UUID()
                    } else {
                        model.tabs.newBrowser()
                    }
                }.keyboardShortcut("l")
                Menu("Go to Tab") {
                    ForEach(Array(model.tabs.items.prefix(9).enumerated()), id: \.element.id) { index, tab in
                        Button(tab.title) {
                            model.revealWorkspace()
                            model.tabs.select(tab)
                        }
                        .keyboardShortcut(KeyEquivalent(Character(String(index + 1))), modifiers: .command)
                    }
                }
                Button("Next Tab") { model.revealWorkspace(); model.tabs.cycle(1) }.keyboardShortcut(.tab, modifiers: .control)
                Button("Previous Tab") { model.revealWorkspace(); model.tabs.cycle(-1) }
                    .keyboardShortcut(.tab, modifiers: [.control, .shift])
                Button("Open App Window") {
                    model.revealWorkspace()
                    model.tabs.show(.app)
                }.keyboardShortcut("a", modifiers: [.command, .shift])
                Button("Review Annotations") {
                    model.showNotes()
                }.keyboardShortcut("i", modifiers: [.command, .shift])
            }
        }
        Settings {
            VStack(alignment: .leading, spacing: 18) {
                HStack {
                    Text("Flight Deck").font(.headline)
                    Spacer()
                    ForEach([FlightDeck.accent, FlightDeck.working, FlightDeck.success,
                             FlightDeck.warning, FlightDeck.error], id: \.self) { color in
                        Circle().fill(color).frame(width: 18, height: 18)
                    }
                }
                Divider()
                Text("Annotation shortcuts").font(.headline)
                Text("V   Select and move     C   Comment     R   Draw region")
                Text("Arrows   Nudge     Shift + arrows   Nudge by 10")
                Text("Return   Add note     Esc   Cancel")
                Text("Shortcuts apply when the annotation canvas has focus.")
                    .foregroundStyle(FlightDeck.muted)
            }
            .padding(FlightDeck.Spacing.transcript)
            .frame(width: 420)
            .background(FlightDeck.panel)
            .foregroundStyle(FlightDeck.text)
            .preferredColorScheme(.dark)
        }
    }
}

private struct WorkspaceWindow: View {
    @EnvironmentObject private var model: DesktopModel
    @State private var sidebarVisible = true
    @State private var sidebarWidth: CGFloat?
    @State private var chatWidth: CGFloat?
    @State private var query = ""
    @State private var expanded = true
    @FocusState private var searching: Bool

    var body: some View {
        GeometryReader { proxy in
            let showsSidebar = sidebarVisible && model.layout != .workspace
            let columns = WorkspaceColumns(width: proxy.size.width, showsSidebar: showsSidebar,
                                           split: model.layout == .split, sidebarWidth: sidebarWidth,
                                           chatWidth: chatWidth)
            HStack(spacing: 0) {
                if showsSidebar {
                    sidebar.font(FlightDeck.TypeScale.sidebar).frame(width: columns.sidebar)
                    WorkspaceDivider(name: "Sidebar width", width: columns.sidebar, preference: $sidebarWidth)
                }
                if model.layout != .workspace {
                    VStack(spacing: 0) {
                        if !sidebarVisible { windowControls }
                        ConversationView()
                    }
                    .frame(width: columns.chat)
                    if model.layout == .split {
                        WorkspaceDivider(name: "Conversation width", width: columns.chat, preference: $chatWidth)
                    }
                }
                if model.layout != .chat {
                    VStack(spacing: 0) {
                        if model.layout == .workspace { windowControls }
                        InspectorWorkspace(tabs: model.tabs)
                    }
                    .frame(maxWidth: .infinity)
                }
            }
            .frame(width: proxy.size.width, height: proxy.size.height)
        }
        .ignoresSafeArea(.container, edges: .top)
        .background(FlightDeck.field)
        .onDisappear { model.tabs.appWindow.stop() }
        .onChange(of: model.root) {
            query = ""
            expanded = true
        }
        .onChange(of: model.searchRequest) {
            if model.layout == .workspace { model.layout = .split }
            sidebarVisible = true
            expanded = true
            searching = true
        }
        .sheet(isPresented: $model.showingProviders, onDismiss: model.finishSetup) {
            ProviderSetup().environmentObject(model)
        }
        .sheet(isPresented: $model.proposing) { ProposalSheet() }
        .sheet(item: $model.editor) { annotation in
            AnnotationEditor(annotation: annotation)
        }
        .alert("Rexy Desktop", isPresented: Binding(
            get: { model.error != nil },
            set: { if !$0 { model.error = nil } }
        )) {
            Button("OK") { model.error = nil }
        } message: {
            Text(model.error ?? "")
        }
    }

    private var windowControls: some View {
        HStack {
            Spacer(minLength: 78)
            if model.tabs.appWindow.active {
                Button { model.tabs.appWindow.stop() } label: {
                    Label("Stop", systemImage: "stop.circle.fill").foregroundStyle(FlightDeck.warning)
                }
                .help("Stop sharing the app window and clear its preview")
            }
            Button {
                if model.layout == .workspace {
                    sidebarVisible = true
                    model.layout = .split
                } else { sidebarVisible.toggle() }
            } label: { Image(systemName: "sidebar.left").frame(width: 26, height: 30) }
                .buttonStyle(.plain).help("Toggle sidebar")
                .accessibilityLabel("Toggle sidebar")
        }
        .foregroundStyle(FlightDeck.muted)
        .frame(height: FlightDeck.Spacing.header).padding(.trailing, 8)
        .background(TitleDragArea())
    }

    private var sidebar: some View {
        VStack(alignment: .leading, spacing: FlightDeck.Spacing.row) {
            windowControls
            Button {
                model.select(UUID().uuidString)
            } label: {
                HStack {
                    Label("New chat", systemImage: "square.and.pencil")
                    Spacer()
                    Text("⌘ N").foregroundStyle(FlightDeck.muted)
                }
                .contentShape(Rectangle())
            }
            .disabled(model.sessionID == nil || model.connecting || model.sending)
            .padding(.horizontal, 9)
            HStack {
                Image(systemName: "magnifyingglass")
                TextField("Search", text: $query, prompt: Text("Search").foregroundColor(FlightDeck.muted))
                    .focused($searching).textFieldStyle(.plain)
                    .onChange(of: query) { expanded = true }
                    .onExitCommand {
                        query = ""
                        searching = false
                    }
                    .onSubmit {
                        if let first = matches.first {
                            model.select(first.id)
                            searching = false
                        }
                    }
                if query.isEmpty {
                    Text("⌘ K").font(.caption)
                } else {
                    Button { query = "" } label: { Image(systemName: "xmark.circle") }
                        .help("Clear search")
                        .accessibilityLabel("Clear conversation search")
                }
            }
            .foregroundStyle(FlightDeck.muted)
            .padding(9)
            .background(searching ? FlightDeck.field : .clear, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            HStack {
                Text("Projects").font(.headline)
                Spacer()
                projectMenu
            }
            .foregroundStyle(FlightDeck.muted)
            .padding(.horizontal, 9)
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 4) {
                    if let root = model.root {
                        Button { expanded.toggle() } label: {
                            Label(root.lastPathComponent, systemImage: expanded ? "folder" : "folder.fill")
                                .font(.headline).lineLimit(1).padding(8)
                        }
                        .help(root.path)
                        if expanded { conversations }
                    } else {
                        Button("Open project…") { model.chooseProject(offline: true) }
                            .padding(9)
                    }
                    ForEach(model.recent.filter { $0 != model.root }, id: \.self) { url in
                        Menu {
                            Button("Open Offline") { model.openProject(url, offline: true) }
                            Button("Open with Provider…") { model.setupProvider(for: url) }
                            Button("Use Rexy Configuration") { model.openProject(url, offline: false) }
                        } label: {
                            Label(url.lastPathComponent, systemImage: "folder").lineLimit(1)
                        }
                        .menuStyle(.borderlessButton).tint(FlightDeck.muted).help(url.path)
                        .padding(8)
                    }
                }
            }
            Divider()
            Button { model.setupProvider(for: model.root) } label: {
                Label("Providers", systemImage: "sparkles")
            }
            .disabled(model.busy)
            .padding(.horizontal, 9)
            SettingsLink { Label("Settings", systemImage: "gearshape") }
                .padding(.horizontal, 9)
        }
        .buttonStyle(.plain)
        .padding(.bottom, 16)
        .padding(.horizontal, 10)
        .background(LinearGradient(colors: [FlightDeck.panel, FlightDeck.field],
                                   startPoint: .topLeading, endPoint: .bottomTrailing))
    }

    private var projectMenu: some View {
        Menu {
            Button("Open Project Offline…") { model.chooseProject(offline: true) }
            Button("Open with Provider…") { model.setupProvider(for: nil) }
                Button("Use Rexy Configuration…") { model.chooseProject(offline: false) }
        } label: {
            Image(systemName: "folder.badge.plus")
        }
        .menuStyle(.borderlessButton).tint(FlightDeck.muted).menuIndicator(.hidden).fixedSize()
        .disabled(model.connecting || model.sending)
        .help("Open project")
    }

    private var matches: [Session] {
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        return term.isEmpty ? model.sessions : model.sessions.filter { $0.name.localizedStandardContains(term) }
    }

    @ViewBuilder
    private var conversations: some View {
        let results = matches
        if results.isEmpty && !query.isEmpty {
            Text("No matching conversations").foregroundStyle(FlightDeck.muted).padding(8)
        }
        ForEach(results) { session in
            let active = model.sessionID == session.id
            Button { model.select(session.id) } label: {
                HStack(spacing: 10) {
                    Circle().fill(active ? FlightDeck.accent : .clear).frame(width: 6, height: 6)
                    Text(session.name).lineLimit(active ? 2 : 1)
                        .foregroundStyle(active ? FlightDeck.text : FlightDeck.muted)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 12).padding(.vertical, 8).frame(minHeight: 34)
                .background(active ? FlightDeck.active : .clear, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
                .contentShape(Rectangle())
            }
            .accessibilityAddTraits(active ? .isSelected : [])
            .help(session.name)
        }
    }
}

struct TitleDragArea: NSViewRepresentable {
    final class DragView: NSView {
        override func mouseDown(with event: NSEvent) { window?.performDrag(with: event) }
    }
    func makeNSView(context: Context) -> NSView { DragView() }
    func updateNSView(_ nsView: NSView, context: Context) {}
}
