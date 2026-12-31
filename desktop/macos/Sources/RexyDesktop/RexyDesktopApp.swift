import Darwin
import SwiftUI
import RexyClient

@MainActor
final class DesktopDelegate: NSObject, NSApplicationDelegate {
    weak var model: DesktopModel?
    var presentAlert: @MainActor (NSAlert) -> NSApplication.ModalResponse = { $0.runModal() }

    private var outsideClick: Any?

    func applicationDidFinishLaunching(_ notification: Notification) {
        // A running Dock tile can retain the icon from a previous in-place build.
        if let file = Bundle.main.object(forInfoDictionaryKey: "CFBundleIconFile") as? String,
           let url = Bundle.main.url(forResource: file, withExtension: nil),
           let icon = NSImage(contentsOf: url) {
            NSApp.applicationIconImage = icon
        }
        outsideClick = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) {
            SheetCancellation.handle($0)
        }
    }

    func applicationWillTerminate(_ notification: Notification) {
        if let outsideClick { NSEvent.removeMonitor(outsideClick) }
        outsideClick = nil
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let model else { return .terminateNow }
        return model.prepareToQuit(present: presentAlert) ? .terminateNow : .terminateCancel
    }
}

@main
struct RexyDesktopApp: App {
    @NSApplicationDelegateAdaptor(DesktopDelegate.self) private var delegate
    @StateObject private var model = DesktopModel()

    init() {
        // A server crash must surface as a failed write, not kill the GUI via SIGPIPE.
        signal(SIGPIPE, SIG_IGN)
    }

    var body: some Scene {
        Window("Rexy", id: "workspace") {
            WorkspaceWindow()
                .disclosureGroupStyle(SectionDisclosureStyle())
                .environmentObject(model)
                .onAppear { delegate.model = model }
                .tint(FlightDeck.accent)
                .foregroundStyle(FlightDeck.text)
                .preferredColorScheme(.dark)
                .frame(minWidth: 970, minHeight: 580)
                .ignoresSafeArea(.container, edges: .top)
                #if REXY_SCREENSHOTS
                .task { await DesktopScreenshots.run(model) }
                #else
                .task { if model.sessionID == nil { model.resumeLastConversation() } }
                #endif
        }
        .defaultSize(width: 1458, height: 880)
        .windowStyle(.hiddenTitleBar)
        .windowToolbarStyle(.unified)
        .commands {
            CommandGroup(replacing: .newItem) {
                CommandButton(model: model, command: .openProject, inMenuBar: true)
                CommandButton(model: model, command: .newProject, inMenuBar: true)
                CommandButton(model: model, command: .offline, inMenuBar: true)
                CommandButton(model: model, command: .provider, inMenuBar: true)
                CommandButton(model: model, command: .configuration, inMenuBar: true)
                Divider()
                CommandButton(model: model, command: .newChat, inMenuBar: true)
                Divider()
                CommandButton(model: model, command: .attach, inMenuBar: true)
                CommandButton(model: model, command: .reopen, inMenuBar: true)
                CommandButton(model: model, command: .browser, inMenuBar: true)
                CommandButton(model: model, command: .quickOpen, inMenuBar: true)
                CommandButton(model: model, command: .openFile, inMenuBar: true)
                CommandButton(model: model, command: .close, inMenuBar: true)
            }
            CommandMenu("Workspace") {
                CommandButton(model: model, command: .palette, inMenuBar: true)
                CommandButton(model: model, command: .search, inMenuBar: true)
                CommandButton(model: model, command: .findInProject, inMenuBar: true)
                Divider()
                CommandButton(model: model, command: .sidebar, inMenuBar: true)
                CommandButton(model: model, command: .workspace, inMenuBar: true)
                CommandButton(model: model, command: .address, inMenuBar: true)
                Menu("Go to Tab") {
                    WorkspaceTabList(model: model, shortcuts: true)
                }
                CommandButton(model: model, command: .next, inMenuBar: true)
                CommandButton(model: model, command: .previous, inMenuBar: true)
                ProjectFilesCommand().environmentObject(model)
                CommandButton(model: model, command: .changes, inMenuBar: true)
                CommandButton(model: model, command: .appWindow, inMenuBar: true)
                #if canImport(SwiftTerm)
                CommandButton(model: model, command: .terminal, inMenuBar: true)
                CommandButton(model: model, command: .terminalLines, inMenuBar: true)
                CommandButton(model: model, command: .terminalScreen, inMenuBar: true)
                #endif
                CommandButton(model: model, command: .reviewContext, inMenuBar: true)
            }
        }
        Settings { DesktopSettings().environmentObject(model) }
    }
}

struct WorkspaceWindow: View {
    @State private var headerHeight = FlightDeck.Spacing.header
    @EnvironmentObject private var model: DesktopModel
    @State private var sidebarWidth: CGFloat?
    @State private var chatWidth: CGFloat?
    @State private var archive = false
    @State private var focusAfterTerminalReview = false
    @State private var searchDestination: SearchSheet.Destination?

    var body: some View {
        GeometryReader { proxy in
            let showsSidebar = model.showsSidebar
            let columns = WorkspaceColumns(width: proxy.size.width, showsSidebar: showsSidebar,
                                           split: !model.showingLibrary && model.layout == .split, sidebarWidth: sidebarWidth,
                                           chatWidth: chatWidth)
            HStack(spacing: 0) {
                if showsSidebar {
                    sidebar.frame(width: columns.sidebar).disabled(model.libraryEditing)
                    WorkspaceDivider(name: "Sidebar width", width: columns.sidebar, range: columns.sidebarRange,
                                     preference: $sidebarWidth)
                }
                if model.showingLibrary {
                    LibraryWorkspace(location: model.libraryLocation, headerHeight: headerHeight,
                                     inset: showsSidebar ? 0 : windowInset)
                        .id(model.connectionKey)
                } else if model.layout != .workspace {
                    ConversationView(headerHeight: headerHeight, headerInset: showsSidebar ? 0 : windowInset)
                        .frame(width: columns.chat)
                    if model.layout == .split {
                        WorkspaceDivider(name: "Conversation width", width: columns.chat, range: columns.chatRange,
                                         preference: $chatWidth)
                    }
                }
                if !model.showingLibrary && model.layout != .chat {
                    InspectorWorkspace(tabs: model.tabs, headerHeight: headerHeight,
                                       headerInset: model.layout == .workspace ? windowInset : 0)
                        .frame(maxWidth: .infinity)
                }
            }
            .frame(width: proxy.size.width, height: proxy.size.height)
            .overlay(alignment: .topLeading) {
                if model.tabs.appWindow.active {
                    PanelButton(icon: "stop.circle.fill", title: "Stop sharing the app window and clear its preview",
                                color: FlightDeck.warning) {
                        model.tabs.appWindow.stop()
                    }
                    .padding(.leading, WorkspaceTitleBar.leading)
                    .frame(height: headerHeight)
                }
            }
            .background(WorkspaceTitleBar(height: $headerHeight).allowsHitTesting(false))
        }
        .background(FlightDeck.field)
        .overlay(alignment: .top) {
            if let receipt = model.copiedContext {
                Label("Context copied · Paste in Search", systemImage: "checkmark")
                    .font(FlightDeck.TypeScale.secondary)
                    .padding(.horizontal, 12).padding(.vertical, 7)
                    .background(FlightDeck.panel, in: Capsule())
                    .shadow(radius: 5)
                    .padding(.top, headerHeight + 8)
                    .allowsHitTesting(false)
                    .task(id: receipt) {
                        try? await Task.sleep(for: .seconds(2))
                        if model.copiedContext == receipt { model.copiedContext = nil }
                    }
            }
        }
        .task(id: model.review.competingIDs.map { "\(model.sessionID ?? "")#\($0)" }) {
            guard let session = model.sessionID, let server = model.workspace else { return }
            await model.review.describeAlternatives(session: session, on: server)
        }
        .onDisappear { model.saveTabs(); model.tabs.appWindow.stop() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in model.refreshGit() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.willTerminateNotification)) { _ in model.saveTabs() }
        .onChange(of: model.tabs.active.id) {
            model.workspacePicker = nil
            if model.tabs.items.isEmpty { model.layout = .chat; model.composerRequest = UUID() }
            if model.review.returningToTab != model.tabs.active.id {
                model.review.showingDraft = false
            }
            model.review.returningToTab = nil
        }
        .onChange(of: model.tabs.items.map(\.id) + [model.tabs.active.id]) { model.saveTabs() }
        .onChange(of: model.layout) { model.saveTabs() }
        .sheet(item: $model.factView, onDismiss: finishLibrary) { tab in
            if let server = model.workspace, let chat = model.activeChat {
                MemoryView(server: server, chat: chat, tab: tab).environmentObject(model)
            }
        }
        .sheet(isPresented: $model.pickingLibrary, onDismiss: finishLibrary) {
            LibraryView().environmentObject(model)
        }
        .onChange(of: model.showingLibrary) {
            if !model.showingLibrary { finishLibrary() }
        }
        .sheet(item: $model.librarySave) { item in
            SaveLibraryItem(item: item, image: nil, fromReply: true) { _ in }.environmentObject(model)
        }
        .sheet(item: $model.searchMode, onDismiss: finishSearch) { mode in
            SearchSheet(mode: mode, archive: archive) { result in
                searchDestination = result
                model.searchMode = nil
            }
        }
        .task(id: model.fileImport?.id) {
            if let request = model.fileImport { await model.importFiles(request) }
        }
        .sheet(isPresented: $model.editingGoal) {
            ChatGoalEditor(goal: model.options.goal).environmentObject(model)
        }
        .alert("Rename conversation", isPresented: Binding(get: { model.renameChat != nil },
            set: { if !$0 { model.renameChat = nil } }), presenting: model.renameChat) { chat in
            TextField("Title", text: $model.renameTitle)
            Button("Rename") { model.rename(chat, to: model.renameTitle.trimmingCharacters(in: .whitespacesAndNewlines)) }
            Button("Cancel", role: .cancel) {}
        }
        .sheet(isPresented: $model.showingProviders, onDismiss: model.finishSetup) {
            ProviderSetup().environmentObject(model)
        }
        .sheet(item: Binding(get: { model.review.preparing }, set: { model.review.preparing = $0 }), onDismiss: {
            if !model.busy { model.composerRequest = UUID() }
        }) { ProposalSheet(previous: $0) }
        .sheet(isPresented: $model.proposing) { ProposalSheet() }
        .sheet(item: Binding(get: { model.review.revision }, set: { model.review.revision = $0 })) {
            ProposalSheet(revision: $0)
        }
        .sheet(item: $model.editor, onDismiss: {
            if focusAfterTerminalReview {
                focusAfterTerminalReview = false
                model.composerRequest = UUID()
            }
        }) { annotation in
            if annotation.isTerminalOutput {
                TerminalReview(pin: annotation) { focusAfterTerminalReview = true }
            } else {
                AnnotationEditor(annotation: annotation, editingText: false)
            }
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

    // Let the search sheet close before presenting a command's picker or editor.
    private func finishLibrary() {
        model.requestedNote = nil
        model.noteReply = nil
        defer { model.libraryFocus = nil }
        guard !model.busy, !model.editingWebNote, model.layout != .workspace else { return }
        if model.libraryFocus?.restore() != true { model.composerRequest = UUID() }
    }

    private func finishSearch() {
        let destination = searchDestination
        searchDestination = nil
        defer { model.searchFocus = nil }
        switch destination {
        case .chat(let result): model.openSearchResult(result)
        case .file(let result): model.openProjectFile(result)
        case .command(let command): model.runCommand(command, remember: true)
        case nil:
            if model.searchFocus?.restore() != true && model.layout == .chat {
                model.composerRequest = UUID()
            }
        }
    }

    private var windowInset: CGFloat {
        WorkspaceTitleBar.leading + (model.tabs.appWindow.active ? WorkspaceTitleBar.buttonSize + 4 : 0)
    }

    private var sidebar: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 0) {
                Spacer()
                PanelButton(icon: "sidebar.left", title: "Hide sidebar", action: model.toggleSidebar)
            }
            .padding(.trailing, 4)
            .frame(height: headerHeight)
            .background(TitleDragArea())
            Button {
                model.runCommand(.newChat)
            } label: {
                HStack {
                    Image(systemName: "square.and.pencil").font(FlightDeck.TypeScale.icon).frame(width: 20)
                    Text("New chat").fontWeight(.medium)
                    Spacer()
                    Text("⌘ N").font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.muted)
                }
                .frame(height: 34)
                .contentShape(Rectangle())
            }
            .buttonStyle(ControlStyle())
            .padding(.top, 5)
            .disabled(model.busy)
            .padding(.horizontal, 9)
            Button { model.runCommand(.search) } label: {
                HStack {
                    Image(systemName: "magnifyingglass").font(FlightDeck.TypeScale.icon).frame(width: 20)
                    Text("Search")
                    Spacer()
                    Text("⌘ K").font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.muted)
                }
                .frame(height: 34)
                .contentShape(Rectangle())
            }
            .buttonStyle(ControlStyle())
            .accessibilityLabel("Search conversations")
            .padding(.horizontal, 9)
            Button { model.runCommand(.library) } label: {
                HStack {
                    Image(systemName: "books.vertical").font(FlightDeck.TypeScale.icon).frame(width: 20)
                    Text("Library")
                    Spacer()
                }
                .frame(height: 34)
                .contentShape(Rectangle())
            }
            .buttonStyle(ControlStyle())
            .background(model.showingLibrary ? FlightDeck.selection : .clear, in: RoundedRectangle(cornerRadius: 8))
            .accessibilityAddTraits(model.showingLibrary ? .isSelected : [])
            .padding(.horizontal, 9)
            HStack {
                Text("Conversations").font(FlightDeck.TypeScale.secondary.weight(.semibold))
                Spacer()
                projectMenu
            }
            .foregroundStyle(FlightDeck.muted)
            .padding(.horizontal, 9)
            .frame(height: 31)
            .padding(.top, 10)
            ProjectSidebar(archive: $archive)
            Hairline().padding(.horizontal, -10)
            SettingsLink {
                HStack {
                    Image(systemName: "gearshape").font(FlightDeck.TypeScale.icon).frame(width: 20)
                    Text("Settings")
                    Spacer()
                    Text("⌘ ,").font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.muted)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(ControlStyle())
            .padding(.horizontal, 9)
            .frame(height: 48)
        }
        .buttonStyle(.plain)
        .padding(.horizontal, 10)
        .background(LinearGradient(colors: [FlightDeck.panel, FlightDeck.field.opacity(0.65)],
                                   startPoint: .topLeading, endPoint: .bottomTrailing))
    }

    private var projectMenu: some View {
        Menu {
            CommandButton(model: model, command: .openProject)
            CommandButton(model: model, command: .newProject)
        } label: {
            Image(systemName: "folder.badge.plus")
        }
        .menuStyle(.borderlessButton).tint(FlightDeck.muted).menuIndicator(.hidden).fixedSize()
        .disabled(model.connecting || model.sending)
        .accessibilityLabel("Add project")
        .help("Open or create a project")
    }
}

struct PanelButton: View {
    struct Bounds: PreferenceKey {
        static let defaultValue: [String: Anchor<CGRect>] = [:]
        static func reduce(value: inout [String: Anchor<CGRect>], nextValue: () -> [String: Anchor<CGRect>]) {
            value.merge(nextValue(), uniquingKeysWith: { _, latest in latest })
        }
    }

    @State private var hovered = false
    let icon: String
    let title: String
    var color: Color = FlightDeck.muted
    let action: () -> Void

    var body: some View {
        HeaderButton(configuration: self)
            .frame(width: WorkspaceTitleBar.buttonSize, height: WorkspaceTitleBar.buttonSize)
            .background(hovered ? FlightDeck.line.opacity(0.19) : .clear,
                        in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
            .onHover { hovered = $0 }
            .anchorPreference(key: Bounds.self, value: .bounds) { [title: $0] }
    }

    // Keep each button's hit area separate from the window drag gesture behind it.
    private struct HeaderButton: NSViewRepresentable {
        let configuration: PanelButton

        final class Control: NSButton {
            var perform: (() -> Void)?

            override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
            override var mouseDownCanMoveWindow: Bool { false }
            @objc func activatePanel() { perform?() }
        }

        func makeNSView(context: Context) -> Control {
            let button = Control()
            button.target = button
            button.action = #selector(Control.activatePanel)
            button.isBordered = false
            button.imagePosition = .imageOnly
            button.symbolConfiguration = .init(pointSize: 14, weight: .regular)
            return button
        }

        func updateNSView(_ button: Control, context: Context) {
            button.perform = configuration.action
            button.image = NSImage(systemSymbolName: configuration.icon, accessibilityDescription: nil)
            button.contentTintColor = NSColor(configuration.color)
            button.toolTip = configuration.title
            button.setAccessibilityLabel(configuration.title)
        }
    }
}

// A hidden title without a toolbar puts the traffic lights in a short caption row.
// Let AppKit lay them out in the same unified row as the SwiftUI pane headers.
struct WorkspaceTitleBar: NSViewRepresentable {
    @Binding var height: CGFloat

    // Reserve room for the wider macOS sharing indicator as well as the window buttons.
    static let leading: CGFloat = 92
    static let buttonSize: CGFloat = 28

    static func height(for topInset: CGFloat) -> CGFloat {
        // Full screen can hide the system title bar. Keep space for the workspace tabs.
        topInset >= 40 ? topInset : FlightDeck.Spacing.header
    }

    final class Anchor: NSView {
        var onHeightChange: ((CGFloat) -> Void)?

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard let window else { return }
            defer {
                // Measure after AppKit has finished installing the unified toolbar.
                DispatchQueue.main.async { [weak self] in
                    guard let self, let window = self.window else { return }
                    let inset = window.frame.height - window.contentLayoutRect.maxY
                    self.onHeightChange?(WorkspaceTitleBar.height(for: inset))
                }
            }
            guard window.toolbar == nil else { return }
            window.toolbarStyle = .unified
            window.titlebarAppearsTransparent = true
            window.titlebarSeparatorStyle = .none
            let toolbar = NSToolbar(identifier: "RexyWorkspace")
            toolbar.displayMode = .iconOnly
            window.toolbar = toolbar
        }
    }

    func makeNSView(context: Context) -> Anchor {
        let anchor = Anchor()
        anchor.onHeightChange = { height = $0 }
        return anchor
    }
    func updateNSView(_ nsView: Anchor, context: Context) {}
}

struct TitleDragArea: View {
    var body: some View {
        if #available(macOS 15, *) {
            Color.clear.contentShape(Rectangle()).gesture(WindowDragGesture())
        } else {
            LegacyDragArea()
        }
    }
}

private struct LegacyDragArea: NSViewRepresentable {
    final class DragView: NSView {
        override func mouseDown(with event: NSEvent) { window?.performDrag(with: event) }
    }
    func makeNSView(context: Context) -> NSView { DragView() }
    func updateNSView(_ nsView: NSView, context: Context) {}
}
