import Darwin
import SwiftUI
import RexyClient

@MainActor
final class DesktopDelegate: NSObject, NSApplicationDelegate {
    weak var model: DesktopModel?
    var presentAlert: @MainActor (NSAlert) -> NSApplication.ModalResponse = { $0.runModal() }

    private var outsideClick: Any?
    var startup: DesktopSpan?

    #if DEBUG
    func applicationDidBecomeActive(_ notification: Notification) {
        DesktopTelemetry.current?.monitor(true)
    }

    func applicationDidResignActive(_ notification: Notification) {
        DesktopTelemetry.current?.monitor(false)
    }
    #endif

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
        #if DEBUG
        DesktopTelemetry.stop()
        #endif
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let model else { return .terminateNow }
        return model.prepareToQuit(present: presentAlert) ? .terminateNow : .terminateCancel
    }
}

struct RexyDesktopApp: App {
    @NSApplicationDelegateAdaptor(DesktopDelegate.self) private var delegate
    @StateObject private var model: DesktopModel

    init() {
        let index = DesktopEntry.launchIndex
        DesktopEntry.launchIndex = nil
        _model = StateObject(wrappedValue: DesktopModel(launchIndex: index))
        // A server crash must surface as a failed write, not kill the GUI via SIGPIPE.
        signal(SIGPIPE, SIG_IGN)
        #if DEBUG
        DesktopTelemetry.configure(TraceConfiguration())
        delegate.startup = DesktopTelemetry.begin(.startup)
        #endif
    }

    var body: some Scene {
        Window("Rexy", id: "workspace") {
            WorkspaceWindow()
                .disclosureGroupStyle(SectionDisclosureStyle())
                .environmentObject(model)
                .onAppear {
                    delegate.model = model
                    delegate.startup?.end()
                    delegate.startup = nil
                }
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
    @State private var sidebarReveal = UUID()
    @State private var searchLinks = ArtefactSearch.Links()
    @State private var splitReader: UUID?
    @State private var focusAfterTerminalReview = false
    @State private var searchDestination: SearchSheet.Destination?

    private var workspace: some View {
        GeometryReader { proxy in
            let showsSidebar = model.showsSidebar
            // Keep the already visible transcript at its split width while expanding a reader.
            // Never mount an invisible chat on launch or for a different tab.
            let browsing = model.showingSearch || model.showingLibrary
            let keepReader = model.layout == .workspace && splitReader == model.tabs.active.id
            // Search temporarily replaces the full body. Keep a mounted chat at
            // its old width so returning does not reconstruct the transcript.
            // A document opened from Search can return to the same draft with Back.
            let searchVisit = model.showingSearch || (model.showingLibrary && model.libraryLocation.searchReturn != nil)
            let fromSearch = model.showingLibrary && model.libraryLocation.searchReturn?.wasOpen == false
            let keepTranscript = (!model.showingLibrary || fromSearch) && (keepReader || (browsing && model.layout != .workspace))
            let columns = WorkspaceColumns(width: proxy.size.width, showsSidebar: showsSidebar || (keepTranscript && model.sidebarVisible),
                                           split: (!model.showingLibrary || fromSearch) && (model.layout == .split || keepReader), sidebarWidth: sidebarWidth,
                                           chatWidth: chatWidth)
            HStack(spacing: 0) {
                if showsSidebar {
                    sidebar(width: columns.sidebar).frame(width: columns.sidebar).disabled(model.libraryEditing)
                    WorkspaceDivider(name: "Sidebar width", width: columns.sidebar, range: columns.sidebarRange,
                                     preference: $sidebarWidth)
                }
                if browsing {
                    // Both destinations fill the same space. Switching between
                    // them does not need to negotiate new split widths.
                    GeometryReader { area in
                        if model.showingSearch {
                            ConversationSearch(location: model.conversationSearch, links: searchLinks, headerHeight: headerHeight,
                                               inset: showsSidebar ? 0 : windowInset) { result in
                                archive = model.projects[result.id.url.path]?.archived.contains(result.id.id) == true
                                model.openSearchResult(result)
                                sidebarReveal = UUID()
                            }
                            .onChange(of: archive, initial: true) { model.conversationSearch.followSidebar(archive: archive) }
                            .frame(width: area.size.width, height: area.size.height)
                        } else {
                            LibraryWorkspace(location: model.libraryLocation, headerHeight: headerHeight,
                                             inset: showsSidebar ? 0 : windowInset)
                                .id(model.connectionKey)
                        }
                    }
                }
                if (!model.showingLibrary && model.layout != .workspace) || keepTranscript {
                    ConversationView(headerHeight: headerHeight, headerInset: showsSidebar ? 0 : windowInset,
                                     retained: keepTranscript)
                        .frame(width: columns.chat)
                        .frame(width: keepTranscript ? 0 : nil)
                        .opacity(keepTranscript ? 0 : 1)
                        .allowsHitTesting(!keepTranscript)
                        .accessibilityHidden(keepTranscript)
                        .onChange(of: model.tabs.active.id, initial: true) {
                            if case .reading = model.tabs.active.content {
                                splitReader = model.tabs.active.id
                            } else {
                                splitReader = nil
                            }
                        }
                        .onDisappear { splitReader = nil }
                    if !browsing && model.layout == .split {
                        WorkspaceDivider(name: "Conversation width", width: columns.chat, range: columns.chatRange,
                                         preference: $chatWidth)
                    }
                }
                if !browsing && model.layout != .chat {
                    InspectorWorkspace(tabs: model.tabs, headerHeight: headerHeight,
                                       headerInset: model.layout == .workspace ? windowInset : 0)
                        .frame(maxWidth: .infinity)
                }
            }
            .onChange(of: searchVisit) { _, active in
                if !active { searchLinks.clear() }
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
        // A native sheet transition stalls the main queue on every invocation.
        // Only transient command and file pickers block the rest of the window.
        .allowsHitTesting(model.searchMode == nil)
        .accessibilityHidden(model.searchMode != nil)
        .disabled(model.searchMode != nil)
        .overlay {
            if let mode = model.searchMode {
                ZStack {
                    Color.black.opacity(0.38).ignoresSafeArea()
                        .onTapGesture { model.searchMode = nil }
                    SearchSheet(mode: mode) { result in
                        searchDestination = result
                        model.searchMode = nil
                    }
                    .environment(\.searchPresentation, $model.searchMode)
                    .clipShape(RoundedRectangle(cornerRadius: 16))
                    .overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(FlightDeck.line))
                    .contentShape(Rectangle())
                    .shadow(radius: 18, y: 8)
                    .accessibilityAddTraits(.isModal)
                }
            }
        }
        .onChange(of: model.searchMode) { previous, current in
            if previous != nil && current == nil { finishSearch() }
        }
    }

    private var trackedWorkspace: some View {
        workspace
        .task(id: model.review.competingIDs.map { "\(model.sessionID ?? "")#\($0)" }) {
            guard let session = model.sessionID, let server = model.workspace else { return }
            await model.review.describeAlternatives(session: session, on: server)
        }
        .onDisappear { model.saveTabs(); model.tabs.appWindow.stop() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in model.refreshGit() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.willTerminateNotification)) { _ in model.saveTabs() }
        .onChange(of: model.tabs.active.id) {
            if model.tabs.items.isEmpty {
                model.finishWorkspaceClose()
                if model.layout == .chat { model.composerRequest = UUID() }
            } else {
                model.workspacePicker = nil
            }
            if model.review.returningToTab != model.tabs.active.id {
                model.review.showingDraft = false
            }
            model.review.returningToTab = nil
        }
        .onChange(of: model.tabs.items.map(\.id) + [model.tabs.active.id]) { model.saveTabs() }
        .onChange(of: model.layout) { model.saveTabs() }
    }

    private var libraryPresentation: some View {
        trackedWorkspace
        .sheet(item: $model.factView, onDismiss: finishLibrary) { tab in
            if let server = model.workspace, let chat = model.activeChat {
                MemoryView(server: server, chat: chat, tab: tab).environmentObject(model)
            }
        }
        .sheet(isPresented: $model.pickingLibrary, onDismiss: finishLibrary) {
            ContextPicker().environmentObject(model)
                .onAppear { model.contextPresented(true) }
        }
        .onChange(of: model.showingLibrary) {
            if !model.showingLibrary {
                if !model.showingSearch { sidebarReveal = UUID() }
                finishLibrary()
            }
        }
        .sheet(item: $model.librarySave) { item in
            SaveLibraryItem(item: item, image: nil, fromReply: true, showSelection: item.kind == .diagram) { _ in }.environmentObject(model)
        }
        .task(id: model.fileImport?.id) {
            if let request = model.fileImport { await model.importFiles(request) }
        }
    }

    var body: some View {
        libraryPresentation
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

    private func finishLibrary() {
        model.contextPresented(false)
        model.requestedNote = nil
        model.noteReply = nil
        defer { model.libraryFocus = nil }
        guard !model.showingSearch, !model.busy, !model.editingWebNote, model.layout != .workspace else { return }
        if model.libraryFocus?.restore() != true { model.composerRequest = UUID() }
    }

    // Dismiss search before presenting a command’s picker or editor.
    private func finishSearch() {
        let destination = searchDestination
        searchDestination = nil
        defer { model.searchFocus = nil }
        switch destination {
        case .project(let url, let move):
            model.chooseProject(url, move: move)
            if move == nil { sidebarReveal = UUID() }
        case .file(let result): model.openProjectFile(result)
        case .command(let command): model.runCommand(command, remember: true)
        case nil:
            if model.searchFocus?.restore() != true && !model.showingSearch && model.layout == .chat {
                model.composerRequest = UUID()
            }
        }
    }

    private var windowInset: CGFloat {
        WorkspaceTitleBar.leading + (model.tabs.appWindow.active ? WorkspaceTitleBar.buttonSize + 4 : 0)
    }

    private func sidebar(width: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 0) {
                Spacer()
                PanelButton(icon: "sidebar.left", title: "Hide sidebar", action: model.toggleSidebar)
            }
            .padding(.trailing, FlightDeck.Spacing.tight)
            .frame(height: headerHeight)
            .background(TitleDragArea())
            Button { model.runCommand(.newChat) } label: {
                navigationLabel("New chat", icon: "square.and.pencil", shortcut: "⌘ N")
            }
            .disabled(model.busy)
            .padding(.top, FlightDeck.Spacing.tight)
            Button { model.runCommand(.search) } label: {
                navigationLabel("Search", icon: "magnifyingglass", shortcut: "⌘ K")
                    .background(model.showingSearch ? FlightDeck.active : .clear,
                                in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            }
            .accessibilityLabel("Search conversations")
            .accessibilityAddTraits(model.showingSearch ? .isSelected : [])
            Button { model.runCommand(.library) } label: {
                navigationLabel("Library", icon: "books.vertical")
                    .background(model.showingLibrary && !model.showingSearch ? FlightDeck.active : .clear,
                                in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            }
            .accessibilityAddTraits(model.showingLibrary && !model.showingSearch ? .isSelected : [])
            // The chat list has the same selection throughout a Search ↔ Library visit.
            ProjectSidebar(archive: $archive, browsing: model.showingSearch || model.showingLibrary,
                           reveal: sidebarReveal, compact: width < 236)
                .padding(.top, FlightDeck.Spacing.small)
            Hairline().padding(.horizontal, -FlightDeck.Spacing.sidebarInset)
            SettingsLink {
                navigationLabel("Settings", icon: "gearshape", shortcut: "⌘ ,")
            }
            .frame(height: FlightDeck.Spacing.toolbar)
        }
        .buttonStyle(ControlStyle())
        .padding(.horizontal, FlightDeck.Spacing.sidebarInset)
        .background(LinearGradient(colors: [FlightDeck.panel, FlightDeck.field.opacity(0.65)],
                                   startPoint: .topLeading, endPoint: .bottomTrailing))
    }

    private func navigationLabel(_ title: String, icon: String, shortcut: String? = nil) -> some View {
        HStack(spacing: FlightDeck.Spacing.small) {
            Image(systemName: icon).font(FlightDeck.TypeScale.icon).frame(width: 20)
            Text(verbatim: title).fontWeight(.medium)
            Spacer(minLength: 0)
            if let shortcut {
                Text(verbatim: shortcut).font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.muted)
            }
        }
        .padding(.horizontal, FlightDeck.Spacing.small)
        .frame(height: FlightDeck.Control.row)
        .contentShape(Rectangle())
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
