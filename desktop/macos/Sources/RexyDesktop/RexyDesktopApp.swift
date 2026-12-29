import Darwin
import SwiftUI
import RexyClient

@MainActor
final class DesktopDelegate: NSObject, NSApplicationDelegate {
    weak var model: DesktopModel?
    var presentAlert: @MainActor (NSAlert) -> NSApplication.ModalResponse = { $0.runModal() }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let model else { return .terminateNow }
        return model.confirmDiscard(quitting: true, present: presentAlert) ? .terminateNow : .terminateCancel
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
                .task { if model.sessionID == nil { model.newChat() } }
                #endif
        }
        .defaultSize(width: 1458, height: 880)
        .windowStyle(.hiddenTitleBar)
        .windowToolbarStyle(.unified)
        .commands {
            CommandGroup(replacing: .newItem) {
                Button("Open Project…") { model.pickProject() }.keyboardShortcut("o")
                Button("New Project…") { model.pickProject(create: true) }
                Button("Open Test Project Offline…") { model.chooseProject(offline: true) }
                Button("Connect Provider…") { model.setupProvider(for: model.root) }
                Button("Use Rexy Configuration…") { model.chooseProject(offline: false) }
                Divider()
                Button("New Conversation") { model.newChat() }
                    .keyboardShortcut("n")
                    .disabled(model.busy)
                Divider()
                Button("Attach Files to Message…") { model.pickAttachments() }
                    .disabled(model.busy || model.sessionID == nil || model.editingWebNote)
                Button("Reopen Closed Tab") {
                    if let issue = model.tabs.reopen() { model.error = issue }
                    else { model.revealWorkspace() }
                }
                    .keyboardShortcut("t", modifiers: [.command, .shift])
                    .disabled(!model.tabs.canReopen)
                Button("New Browser Tab") { model.newBrowser() }.keyboardShortcut("t")
                Button("Open File…") { model.chooseFile() }.keyboardShortcut("o", modifiers: [.command, .shift])
                Button("Close Workspace Tab") { model.tabs.close(model.tabs.active) }
                    .keyboardShortcut("w", modifiers: [.shift, .command])
                    .disabled(model.layout == .chat)
            }
            CommandMenu("Workspace") {
                Button("Search Conversations") { model.searchRequest = UUID() }.keyboardShortcut("k")
                Button("Toggle Sidebar") { model.toggleSidebar() }.keyboardShortcut("s", modifiers: [.control, .command])
                Button("Toggle Workspace") { model.toggleWorkspace() }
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
                Button("Show Files") {
                    if model.hasProject {
                        model.revealWorkspace()
                        model.tabs.show(.files(nil))
                    } else { model.pickProject(move: true, showFiles: true) }
                }
                Button("Show Changes") { model.showEdits() }
                Button("Open App Window") {
                    model.revealWorkspace()
                    model.tabs.show(.app)
                }.keyboardShortcut("a", modifiers: [.command, .shift])
                Button("Review Annotations") {
                    model.showNotes()
                }.keyboardShortcut("i", modifiers: [.command, .shift])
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
    @State private var query = ""
    @State private var results = SidebarResults()
    @State private var archive = false
    @FocusState private var searching: Bool

    var body: some View {
        GeometryReader { proxy in
            let showsSidebar = model.showsSidebar
            let columns = WorkspaceColumns(width: proxy.size.width, showsSidebar: showsSidebar,
                                           split: model.layout == .split, sidebarWidth: sidebarWidth,
                                           chatWidth: chatWidth)
            HStack(spacing: 0) {
                if showsSidebar {
                    sidebar.frame(width: columns.sidebar)
                    WorkspaceDivider(name: "Sidebar width", width: columns.sidebar, preference: $sidebarWidth)
                }
                if model.layout != .workspace {
                    ConversationView(headerHeight: headerHeight, headerInset: showsSidebar ? 0 : windowInset)
                        .frame(width: columns.chat)
                    if model.layout == .split {
                        WorkspaceDivider(name: "Conversation width", width: columns.chat, preference: $chatWidth)
                    }
                }
                if model.layout != .chat {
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
        .onDisappear { model.saveTabs(); model.tabs.appWindow.stop() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in model.refreshGit() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.willTerminateNotification)) { _ in model.saveTabs() }
        .onChange(of: model.tabs.active.id) {
            if model.tabs.items.isEmpty { model.layout = .chat; model.composerRequest = UUID() }
            model.review.showingDraft = false
            model.saveTabs()
        }
        .onChange(of: model.layout) { model.saveTabs() }
        .onChange(of: model.root) {
            query = ""
        }
        .onChange(of: query) { model.messageLocation = nil }
        .onChange(of: model.searchRequest) {
            if model.layout == .workspace { model.layout = .split }
            model.sidebarVisible = true
            searching = true
        }
        .sheet(isPresented: $model.showingProviders, onDismiss: model.finishSetup) {
            ProviderSetup().environmentObject(model)
        }
        .sheet(item: $model.sourceQuery) { query in SourceResults(query: query).environmentObject(model) }
        .sheet(isPresented: $model.proposing) { ProposalSheet() }
        .sheet(item: Binding(get: { model.review.revision }, set: { model.review.revision = $0 })) {
            ProposalSheet(revision: $0)
        }
        .sheet(item: $model.editor) { annotation in
            AnnotationEditor(annotation: annotation, editingText: false)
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

    private var windowInset: CGFloat {
        WorkspaceTitleBar.leading + (model.tabs.appWindow.active ? WorkspaceTitleBar.buttonSize + 4 : 0)
    }

    private var sidebar: some View {
        let scope = SidebarScope(model, query: query, archive: archive)
        return VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 0) {
                Spacer()
                PanelButton(icon: "sidebar.left", title: "Hide sidebar", action: model.toggleSidebar)
            }
            .padding(.trailing, 4)
            .frame(height: headerHeight)
            .background(TitleDragArea())
            Button {
                model.newChat()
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
            .padding(.top, 5)
            .disabled(model.busy)
            .padding(.horizontal, 9)
            HStack {
                Image(systemName: "magnifyingglass").font(FlightDeck.TypeScale.icon).frame(width: 20)
                TextField("Search", text: $query, prompt: Text(""))
                    .accessibilityLabel("Search conversations")
                    .help("Search chat titles and messages in the open project. Other projects show title matches only.")
                    .overlay(alignment: .leading) {
                        if query.isEmpty && !searching {
                            Text("Search").foregroundStyle(FlightDeck.muted)
                                .allowsHitTesting(false).accessibilityHidden(true)
                        }
                    }
                    .focused($searching).textFieldStyle(.plain)
                    .onExitCommand {
                        query = ""
                        searching = false
                    }
                    .onSubmit {
                        if model.openFirstMatch(query, archived: archive, matches: results.matches(for: scope, in: model)) {
                            searching = false
                        }
                    }
                if query.isEmpty {
                    Text("⌘ K").font(FlightDeck.TypeScale.caption)
                } else {
                    Button { query = "" } label: { Image(systemName: "xmark.circle") }
                        .help("Clear search")
                        .accessibilityLabel("Clear conversation search")
                }
            }
            .foregroundStyle(FlightDeck.muted)
            .padding(.horizontal, 9)
            .frame(height: 34)
            .background(searching ? FlightDeck.field : .clear, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            HStack {
                Text("Conversations").font(FlightDeck.TypeScale.secondary.weight(.semibold))
                Spacer()
                projectMenu
            }
            .foregroundStyle(FlightDeck.muted)
            .padding(.horizontal, 9)
            .frame(height: 31)
            .padding(.top, 10)
            ProjectSidebar(query: query, scope: scope, results: $results, archive: $archive)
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
            Button("Open Project…") { model.pickProject() }
            Button("New Project…") { model.pickProject(create: true) }
            Divider()
            Button("Open Test Project Offline…") { model.chooseProject(offline: true) }
            Button("Use Rexy Configuration…") { model.chooseProject(offline: false) }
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

    let icon: String
    let title: String
    var color: Color = FlightDeck.muted
    let action: () -> Void

    var body: some View {
        HeaderButton(configuration: self)
            .frame(width: WorkspaceTitleBar.buttonSize, height: WorkspaceTitleBar.buttonSize)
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
