import AppKit
import Observation
import RexyClient
import SwiftUI

@Observable
private final class ComposerInput {
    var text = ""
    var hasText = false
    var ranking: [KnowledgeIndex.Ranked]?
}

// A panel transition or passage jump should refresh only the views that use it.
@Observable
private final class WorkspacePresentation {
    var mode = LayoutMode.chat
    var showingSearch = false
    var showingLibrary = false
    var target: DesktopModel.MessageLocation?
    var picker: WorkspacePicker?
    var composerRequest = UUID()
}

@MainActor
final class DesktopModel: ObservableObject {
    @Published private(set) var root: URL?
    @Published var sessions: [Session] = [] { didSet { recordHistory() } }
    @Published private(set) var sessionID: String?
    let replyCache = ReplyCache()
    // During initial replay the pane displays a progress indicator. Buffer
    // events in order without invalidating the whole window for each page.
    // Finishing replay or disconnecting publishes the accumulated history.
    private(set) var transcript = Transcript() {
        willSet {
            if !loadingTranscript { objectWillChange.send() }
        }
    }
    @Published private(set) var loadingTranscript = true
    @Published var connecting = false
    @Published var organizing = false
    @Published private(set) var sending = false
    @Published private(set) var offline = true
    @Published private(set) var provider: Provider?
    @Published private(set) var catalog: ModelCatalog?
    @Published private(set) var changingAccess = false
    @Published private(set) var changingModel = false
    @Published private var modelRefresh: Task<Void, Never>?
    var refreshing: Bool { modelRefresh != nil }
    @Published var showingProviders = false
    var providerTarget: URL?
    private(set) var connectionRecovery: (slot: String, reason: String)?

    var settingUpProject: Bool {
        guard let target = providerTarget else { return false }
        return !isChats(target)
    }

    func connectionName(for choice: Provider) -> String {
        if let reviewTarget { return reviewTarget.connectionName }
        let prior = connectionRecovery?.slot ?? targetSlot
        guard let prior, prior.hasPrefix(choice.rawValue + "-") else { return "" }
        let name = String(prior.dropFirst(choice.rawValue.count + 1))
        return (try? ProviderProfile.connectionName(choice, name: name)) == prior ? name : ""
    }

    private(set) var reviewTarget: PendingReview?
    #if REXY_SCREENSHOTS
    var sampleProvider: Provider = .chatgpt
    #endif
    var preferredProvider: Provider {
        #if REXY_SCREENSHOTS
        return sampleProvider
        #else
        if let provider = reviewTarget?.provider { return provider }
        if let recovery = connectionRecovery, let raw = recovery.slot.split(separator: "-").first,
           let choice = Provider(rawValue: String(raw)) { return choice }
        let saved = targetSlot?.components(separatedBy: "-").first
        return Provider(rawValue: saved ?? UserDefaults.standard.string(forKey: "lastProvider") ?? "") ?? .chatgpt
        #endif
    }
    // Stable storage identity, independent of the current inference provider.
    private(set) var historyConnection: String?
    private(set) var historyRecovery: (slot: String, reason: String)?
    var activeConnection: String? { historyRecovery?.slot ?? activeProfile?.connection }
    var targetSlot: String? {
        guard let target = providerTarget else { return nil }
        if target == root { return activeConnection }
        let history = projects[target.path]
        return history?.providerSlot(for: historyTarget ?? history?.lastSession)
    }
    var canSwitchProvider: Bool {
        !busy && !generating && !paused && !stopping && waiting.isEmpty && editor == nil && !hasWorkRunning(in: root)
    }
    struct Setup {
        let profile: ProviderProfile
        let selected: String
        let models: [ProviderModel]
    }

    var pendingProfile: Setup?
    var providerModels: [ProviderModel] = []

    var modelOptions: [ModelCatalog.Entry] {
        guard let catalog else { return [] }
        if provider != nil { return catalog.entries(for: providerModels) }
        return catalog.choices.models.filter { !$0.id.isEmpty }
    }
    @Published var error: String?
    @Published var copiedContext: UUID?
    // Only views reading the draft need to update on each keystroke.
    private let input = ComposerInput()
    var draft: String {
        get { input.text }
        set {
            guard newValue != input.text else { return }
            input.text = newValue
            let hasText = !newValue.isEmpty
            if input.hasText != hasText { input.hasText = hasText }
            rankDraft()
        }
    }
    @Published private(set) var waiting: [Workspace.WaitingMessage] = []
    var readingChat: SidebarChat?
    @Published var work = [SidebarChat: ChatWork]()
    var monitors = [SidebarChat: Task<Void, Never>]()
    var backgroundServers = [SidebarChat: Workspace]()
    var openingServer: Workspace?
    private var queueVersion = UUID()
    @Published private(set) var paused = false
    @Published private(set) var progress: RequestProgress?
    @Published private(set) var stopping = false
    @Published private(set) var steering = false
    private var generatingReply = false
    var generating: Bool { progress != nil }
    @Published var suggestActions = false
    @Published var options = ComposerOptions()
    @Published private(set) var repository: GitProject?
    @Published private(set) var inputTokens: Int?
    @Published private(set) var tokenLimit: Int?
    @Published var diskRevision = UUID()
    @Published private(set) var pendingReviews: [PendingReview]?
    var pendingInWorktree: Bool? { pendingReviews.map { !$0.isEmpty } }
    private var gitTask: Task<Void, Never>?
    @Published var annotations: [Annotation] = []
    @Published var fileImport: FileImport?
    @Published var editor: Annotation?
    @Published var review = ReviewModel()
    @Published var proposing = false
    @Published var tabs = WorkspaceTabs()
    private let presentation = WorkspacePresentation()
    var layout: LayoutMode {
        get { presentation.mode }
        set { presentation.mode = newValue }
    }
    var workspacePicker: WorkspacePicker? {
        get { presentation.picker }
        set { presentation.picker = newValue }
    }
    @Published private(set) var localDraft = false
    @Published var previous: [EarlierChat] = []
    @Published var includePrevious = true
    var connectionKey: String { historyConnection ?? (offline ? "offline" : "configured") }

    private func draftKey(_ url: URL, _ connection: String) -> String {
        connection + ":" + url.path
    }
    @Published var sidebarVisible = true

    var showsSidebar: Bool { sidebarVisible && (showingSearch || showingLibrary || layout != .workspace) }

    func toggleSidebar() {
        if !showingSearch && !showingLibrary && layout == .workspace {
            sidebarVisible = true
            layout = .split
        } else {
            sidebarVisible.toggle()
        }
    }

    func toggleWorkspace() {
        if layout == .chat {
            DesktopTelemetry.interaction(.workspaceOpen)
            if tabs.items.isEmpty { tabs.returnToPicker = true }
            workspacePicker = tabs.items.isEmpty ? WorkspacePicker(tabs) : nil
            layout = .split
        } else {
            let picker = workspacePicker
            tabs.returnToPicker = false
            workspacePicker = nil
            layout = .chat
            picker?.finish(nil, in: self)
        }
    }

    func cancelWorkspacePicker() {
        let picker = workspacePicker
        workspacePicker = nil
        if tabs.items.isEmpty {
            tabs.returnToPicker = false
            layout = .chat
        }
        picker?.finish(nil, in: self)
    }

    // Expanding the workspace removes the composer and its AppKit field editor.
    private var expandedSelection: (session: String, range: NSRange)?

    func rememberComposerSelection() {
        expandedSelection = nil
        if let sessionID, let editor = NSApp.keyWindow?.firstResponder as? NSTextView,
           editor.isEditable, !editor.hasMarkedText(), editor.string == draft {
            expandedSelection = (sessionID, editor.selectedRange())
        }
    }

    func toggleWorkspaceFocus() {
        guard !tabs.items.isEmpty else { return }
        if layout != .workspace { rememberComposerSelection() }
        #if DEBUG
        if case .reading(let location) = tabs.active.content {
            location.resize?.end([.cancelled: 1])
            location.resize = DesktopTelemetry.begin(layout == .workspace ? .split : .expand)
        }
        #endif
        layout = layout == .workspace ? .split : .workspace
    }

    private(set) var followUpRequest: UUID?

    func focusFollowUp() {
        let request = UUID()
        followUpRequest = request
        if let sessionID, layout == .workspace {
            expandedSelection = (sessionID, NSRange(location: draft.utf16.count, length: 0))
        }
        revealConversation()
        composerRequest = request
    }

    func takeComposerSelection() -> NSRange? {
        defer { expandedSelection = nil }
        guard let saved = expandedSelection, saved.session == sessionID,
              NSMaxRange(saved.range) <= draft.utf16.count else { return nil }
        return saved.range
    }
    let conversationSearch = SearchLocation()
    var showingSearch: Bool { presentation.showingSearch }

    func showSearch(project: URL? = nil) {
        guard !libraryEditing else { return }
        if !showingSearch {
            if !showingLibrary && layout != .workspace { rememberComposerSelection() }
            DesktopTelemetry.interaction(.searchOpen)
            conversationSearch.beginOpening(inProject: project != nil)
            if project == nil && conversationSearch.artefacts {
                conversationSearch.prepareSavedRead(self)
            }
            presentation.showingSearch = true
        }
        conversationSearch.focus(project: project, available: sortedProjects)
    }

    func leaveSearch() {
        guard showingSearch else { return }
        DesktopTelemetry.interaction(.searchClose)
        conversationSearch.finishVisit()
        presentation.showingSearch = false
    }

    var searchFocus: SearchFocus?
    var libraryFocus: SearchFocus?
    var showingLibrary: Bool {
        get { presentation.showingLibrary }
        set { presentation.showingLibrary = newValue }
    }
    // A reply may open a workspace tab. Reopening Library in the same chat restores its panel.
    @Published private var discussion: LibraryDiscussion?
    var libraryDiscussion: LibraryDiscussion? {
        get { showingLibrary ? discussion : nil }
        set { discussion = newValue }
    }
    private var contextTransition: DesktopSpan?
    @Published var pickingLibrary = false {
        willSet {
            guard newValue != pickingLibrary else { return }
            contextTransition?.finish(cancelled: true)
            contextTransition = DesktopTelemetry.begin(newValue ? .contextOpen : .contextClose)
        }
    }

    func contextPresented(_ visible: Bool) {
        guard visible == pickingLibrary else { return }
        contextTransition?.finish(cancelled: false)
        contextTransition = nil
    }

    @Published var libraryEditing = false
    var libraryLocation = LibraryLocation()
    var requestedNote: ConnectedNote?
    var noteReply: String?
    @Published var factView: FactTab?
    @Published private(set) var lastFactCount = 0
    @Published var knowledge = ChatKnowledge()
    @Published var libraryRevision = UUID()
    @Published var libraryGrants = [SidebarChat: LibraryGrant]()
    var knowledgeLoad: Task<Void, Never>?
    var knowledgeSearch: Task<Void, Never>?
    var knowledgeRank: [KnowledgeIndex.Ranked]? {
        get { input.ranking }
        set { input.ranking = newValue }
    }
    @Published var libraryReceipt: LibraryReceipt?
    @Published var librarySave: LibraryItem?
    @Published var searchMode: SearchMode? {
        willSet {
            if searchMode != nil && newValue == nil { DesktopTelemetry.interaction(.searchClose) }
        }
    }
    @Published var editingGoal = false
    @Published var renameChat: SidebarChat?
    @Published var renameTitle = ""
    @Published var findRequest = UUID()
    var messageLocation: MessageLocation? {
        get { presentation.target }
        set { presentation.target = newValue }
    }
    @Published var attachmentSearch: (chat: SidebarChat, id: UUID)?
    var composerRequest: UUID {
        get { presentation.composerRequest }
        set { presentation.composerRequest = newValue }
    }
    @Published private(set) var newTurn = UUID()
    @Published var recent: [URL] = [] {
        didSet { historyDefaults.set(recent.map(\.path), forKey: Self.orderKey) }
    }

    @Published var projects: [String: ProjectHistory] = [:] {
        didSet {
            if let data = try? JSONEncoder().encode(projects) { historyDefaults.set(data, forKey: Self.historyKey) }
        }
    }
    var historyTarget: String?
    private let serverOverride: URL?
    private let sessionsOverride: URL?
    let historyDefaults: UserDefaults

    init(server: URL? = nil, sessionsDirectory: URL? = nil, historyDefaults: UserDefaults = .standard) {
        serverOverride = server
        sessionsOverride = sessionsDirectory
        self.historyDefaults = historyDefaults
        if let data = historyDefaults.data(forKey: Self.historyKey),
           let stored = try? JSONDecoder().decode([String: ProjectHistory].self, from: data) {
            let order = historyDefaults.stringArray(forKey: Self.orderKey) ?? []
            projects = stored
            recent = Self.restoreOrder(order, projects: stored)
        }
        if historyDefaults.string(forKey: "desktop.draftArchive.v1") != nil {
            do { restored = try DraftArchive.read(archiveLocation()) }
            catch {
                archiveUnreadable = true
                self.error = "Couldn’t restore local drafts. The saved copy is unchanged."
            }
        }
    }

    @Published private(set) var connectionIssue: String?
    var disconnected: Bool { connectionIssue != nil }
    private(set) var workspace: Workspace?
    private(set) var activeProfile: ProviderProfile?
    private var stream: Task<Void, Never>?
    private var pollDelay: Task<Void, Never>?
    private var lastAdmission: ContinuousClock.Instant?
    struct MessageLocation: Equatable {
        let session: String
        let sequence: Int64
        let project: String
        enum Target: Equatable { case message, reading(section: Int?) }
        var target = Target.message
        let request = UUID()
    }

    func hasWork(_ id: String) -> Bool {
        if let root, restored.conversations[draftKey(root, connectionKey)]?[id] != nil { return true }
        guard let saved = drafts[id] else { return false }
        return saved.unsent || !saved.options.goal.isEmpty || !saved.tabs.items.isEmpty || saved.reviewCount > 0
    }

    func draftStatus(_ id: String) -> (text: String, count: Int) {
        guard let root, let value = composerDraft(id, in: root, connection: connectionKey) else { return ("", 0) }
        return (value.text, value.annotations.count)
    }

    // A named conversation only needs a badge. Avoid rebuilding the
    // sidebar for every keystroke after the draft becomes nonempty.
    func sidebarDraft(_ id: String, in url: URL, connection: String, needsTitle: Bool)
        -> (title: String?, unsent: Bool, attachments: Int) {
        if !needsTitle, id == sessionID, url == root, connection == connectionKey {
            return (nil, input.hasText || options.plan || !annotations.isEmpty, annotations.count)
        }
        let saved = composerDraft(id, in: url, connection: connection)
        return (needsTitle ? saved?.sidebarTitle : nil, saved?.unsent == true, saved?.annotations.count ?? 0)
    }

    func composerDraft(_ id: String, in url: URL, connection: String) -> ComposerDraft? {
        let key = draftKey(url, connection)
        if url == root && connection == connectionKey {
            if id == sessionID { return currentComposer }
            return drafts[id]?.content ?? restored.conversations[key]?[id]
        }
        return savedDrafts[key]?.conversations[id]?.content ?? restored.conversations[key]?[id]
    }

    func draftMatch(_ id: String, term: String, project: URL? = nil, connection: String? = nil) -> ConversationMatch? {
        guard let url = project ?? root, let value = composerDraft(id, in: url, connection: connection ?? connectionKey) else { return nil }
        return value.match(term)?.hit
    }

    func lastPendingCount(_ id: String) -> Int? {
        id == sessionID ? review.pending : drafts[id]?.reviewCount
    }

    private struct Draft {
        let reviewCount: Int
        let text: String
        let annotations: [Annotation]
        let tabs: WorkspaceTabs
        let options: ComposerOptions
        let suggestActions: Bool
        let pending: Prompt?
        let includePrevious: Bool
        var content: ComposerDraft {
            ComposerDraft(text: text, annotations: annotations, options: options, suggestActions: suggestActions,
                          includePrevious: includePrevious)
        }
        @MainActor var unsent: Bool { options.plan || !text.isEmpty || !annotations.isEmpty || tabs.hasUnfinishedNote }
    }

    // Different connections can have the same session ID. Never transfer their
    // pending requests, attachments or WebKit tabs across the connection boundary.
    private struct SavedDrafts {
        var lastSession: String?
        var conversations: [String: Draft]
    }

    private var savedDrafts: [String: SavedDrafts] = [:]
    private var drafts: [String: Draft] = [:]
    private var pending: Prompt?
    private var restored = DraftArchive()
    private var archiveUnreadable = false

    var title: String {
        root.flatMap { projects[$0.path]?.rows.first { $0.id == sessionID }?.name } ?? "New conversation"
    }

    var conversationText: String {
        let earlier = previous.flatMap(\.lines).map(\.text)
        let current = transcript.messages.compactMap { event -> String? in
            guard let text = event.text else { return nil }
            return event.kind == "user" ? EarlierChat.visibleText(text, prior: previous) : text
        }
        return (earlier + current).joined(separator: "\n\n")
    }

    func setGoal(_ value: String) {
        guard let sessionID else { return }
        options.goal = value
        historyDefaults.set(value.isEmpty ? nil : value, forKey: tabKey(sessionID) + ".goal")
        composerRequest = UUID()
    }

    var message: String { message(with: annotations) }
    var outgoingText: String { message.trimmingCharacters(in: .whitespacesAndNewlines) }
    // Explicit review requests already have a purpose. Action examples belong to chat only.
    var reviewMessage: String { Annotation.message(draft, with: annotations) }

    func message(with annotations: [Annotation], draft proposed: String? = nil) -> String {
        let base = baseMessage(with: annotations, draft: proposed)
        let hits = matches(for: proposed ?? draft, request: base, attachments: annotations)
            .filter { !knowledge.excluded.contains($0.id) }
        guard !hits.isEmpty else { return base }
        return baseMessage(with: annotations, draft: proposed, sources: KnowledgeIndex.context(hits))
    }

    func baseMessage(with annotations: [Annotation], draft proposed: String? = nil, sources: String = "") -> String {
        var text = options.applying(to: Annotation.message(proposed ?? draft, with: annotations) + sources)
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return "" }
        if includePrevious, !continuation.isEmpty {
            text += EarlierChat.marker + continuation
        }
        guard suggestActions, !offline else { return text }
        return text + "\n" + DesktopAction.instructions
    }

    var hasUnsentWork: Bool {
        options.plan || !draft.isEmpty || !annotations.isEmpty || editor != nil || tabs.hasUnfinishedNote ||
            drafts.values.contains(where: \.unsent) || savedDrafts.values.contains { $0.conversations.values.contains(where: \.unsent) } || restored.conversations.values.contains { !$0.isEmpty }
    }

    func confirmDiscard(quitting: Bool = false,
                        present: @MainActor (NSAlert) -> NSApplication.ModalResponse = { $0.runModal() }) -> Bool {
        guard hasUnsentWork else { return true }
        let alert = NSAlert()
        alert.messageText = "Discard unsent drafts and annotations?"
        alert.informativeText = quitting
            ? "Rexy couldn’t save drafts on this Mac. If you quit, you may lose unsent messages and attachments."
            : "Unsent messages and annotations will be discarded."
        alert.addButton(withTitle: "Cancel")
        alert.addButton(withTitle: quitting ? "Discard and Quit" : "Discard and Open")
        return present(alert) == .alertSecondButtonReturn
    }

    func follow(_ url: URL) {
        if BrowserModel.allowed(url) {
            revealWorkspace()
            tabs.openPage(url)
            return
        }
        guard hasProject, let root else { return }
        let path = url.scheme == "rexy-file" ? String(url.path.dropFirst()) : url.relativeString
        guard let file = WorkspaceReference.file(path, root: root) else {
            error = "This link is outside the project or the file is unavailable."
            return
        }
        revealWorkspace()
        let line = url.scheme == "rexy-file" ? url.fragment.flatMap(Int.init) : nil
        tabs.showFile(file, lines: line.map { $0...$0 })
    }

    func newBrowser() {
        revealWorkspace()
        tabs.newBrowser()
    }

    func revealWorkspace() {
        leaveSearch()
        if libraryDiscussion != nil {
            guard !libraryEditing else {
                error = "Finish saving the page before opening a workspace tab."
                return
            }
            showingLibrary = false
        }
        if workspacePicker != nil { workspacePicker = nil }
        if layout == .chat { layout = .split }
    }

    private func including(_ annotation: Annotation) -> [Annotation] {
        var notes = annotations
        if let index = notes.firstIndex(where: { $0.id == annotation.id }) {
            notes[index] = annotation
        } else {
            notes.append(annotation)
        }
        return notes
    }

    func projectedBytes(for annotation: Annotation) -> Int {
        message(with: including(annotation)).trimmingCharacters(in: .whitespacesAndNewlines).utf8.count
    }

    func stageWebChange(_ annotation: Annotation, in browser: BrowserModel) {
        guard browser.surfaceID == annotation.surfaceID, sessionID != nil, !connecting, !sending else { return }
        if let value = annotation.selection, let id = value.webTargetID, value.hasChanges,
           annotation.note.isEmpty, !annotation.includeLabel {
            browser.stagedTargets.insert(id)
        }
        attach(annotation, focusComposer: false)
    }

    func attach(_ annotation: Annotation, focusComposer: Bool = true) {
        guard sessionID != nil, !connecting, !sending else { return }
        annotations = including(annotation)
        if let surface = annotation.surfaceID, let selection = annotation.selection,
           let tab = tabs.items.first(where: { $0.id == annotation.tabID }),
           case .browser(let browser) = tab.content, browser.surfaceID == surface {
            let tabID = tab.id
            browser.targetsChanged = { [weak self] surviving, unchangedViewport in
                guard let self, self.tabs.items.contains(where: { $0.id == tabID }) else { return }
                for index in self.annotations.indices {
                    let pin = self.annotations[index]
                    guard pin.surfaceID == surface, let value = pin.selection else { continue }
                    let retained = value.webTargetID.map(surviving.contains) ?? (value.viewport == unchangedViewport)
                    if !retained { self.annotations[index].detachWebTarget() }
                }
            }
            browser.placementChanged = { [weak self, weak browser] value in
                guard let self, let browser, !self.sending, let id = value.webTargetID,
                      self.tabs.items.contains(where: { $0.id == tabID }) else { return }
                self.syncPlacement(value, in: browser, surface: surface, tabID: tabID, target: id)
            }
            if let target = selection.webTargetID,
               selection.replacementText != browser.history.placements[target]?.replacementText {
                browser.history.record(selection)
            }
        }
        // Keep the viewport stable for both regions and individual elements.
        if !focusComposer || (layout == .workspace && annotation.selection?.unit == .css) { return }
        revealConversation()
        composerRequest = UUID()
    }

    private func syncPlacement(_ value: SurfaceSelection, in browser: BrowserModel, surface: UUID,
                               tabID: UUID, target: Int) {
        let staged = browser.stagedTargets.contains(target)
        guard let index = annotations.firstIndex(where: {
            $0.surfaceID == surface && $0.selection?.webTargetID == target
        }) else {
            if staged && value.hasChanges {
                annotations.append(browser.annotation(tabID: tabID, selection: value))
            }
            return
        }
        let pin = annotations[index]
        if staged && !value.hasChanges && pin.note.isEmpty && !pin.includeLabel {
            annotations.remove(at: index)
        } else if pin.selection != value {
            annotations[index].updatePlacement(value)
        }
    }

    func remove(_ annotation: Annotation) {
        guard !sending else { return }
        annotations.removeAll { $0.id == annotation.id }
        if let value = annotation.selection, let id = value.webTargetID,
           let tab = tabs.items.first(where: { $0.id == annotation.tabID }),
           case .browser(let browser) = tab.content, browser.surfaceID == annotation.surfaceID {
            browser.stagedTargets.remove(id)
            if browser.history.placements[id] != nil { browser.history.record(value.original) }
        }
    }

    func chooseFile() {
        guard hasProject else { return }
        let panel = NSOpenPanel()
        panel.directoryURL = root
        if panel.runModal() == .OK, let url = panel.url {
            revealWorkspace()
            tabs.show(.files(url.resolvingSymlinksInPath().standardizedFileURL))
        }
    }

    static func support() throws -> URL {
        try FileManager.default.url(for: .applicationSupportDirectory, in: .userDomainMask,
                                    appropriateFor: nil, create: true)
            .appendingPathComponent("RexyDesktop", isDirectory: true)
    }

    var busy: Bool { connecting || organizing || sending || changingAccess || changingModel || review.deciding || review.reversing }

    var providerFailure: Event? {
        guard !disconnected, !paused, !generating else { return nil }
        return transcript.providerFailure
    }

    func repairProvider() {
        guard let root, providerFailure?.needsProviderSignIn == true, !busy else { return }
        if activeProfile == nil {
            openProject(root, offline: false, requested: sessionID, retry: true)
        } else {
            setupProvider(for: root)
        }
    }

    func setupProvider(for target: URL?, review: PendingReview? = nil,
                       recovery: (slot: String, reason: String)? = nil) {
        guard !busy, !showingProviders else { return }
        if target == root && !canSwitchProvider {
            error = "Finish pending work before changing providers."
            return
        }
        historyTarget = target == root && historyConnection != nil ? sessionID : nil
        reviewTarget = review
        connectionRecovery = recovery ?? (target == root ? historyRecovery : nil)
        providerTarget = target
        showingProviders = true
    }

    func finishSetup() {
        defer {
            pendingProfile = nil
            providerTarget = nil
            historyTarget = nil
            reviewTarget = nil
            connectionRecovery = nil
        }
        guard let setup = pendingProfile else {
            if providerTarget == root, !draft.isEmpty { composerRequest = UUID() }
            return
        }
        if let reviewTarget, let providerTarget {
            guard setup.profile.connection == reviewTarget.connection else {
                error = "Connect to \(reviewTarget.source) to open this proposal."
                return
            }
            openProject(providerTarget, offline: false, setup: setup, requested: reviewTarget.session, showReview: true)
        } else if let providerTarget {
            let requested = historyTarget ?? (providerTarget == root && historyConnection != nil ? sessionID : nil)
            if localDraft && providerTarget == root {
                openProject(providerTarget, offline: false, setup: setup, requested: UUID().uuidString, moving: true)
            } else {
                openProject(providerTarget, offline: false, setup: setup, requested: requested)
            }
        } else {
            if let chatsURL { openProject(chatsURL, offline: false, setup: setup) }
        }
    }

    func chooseProject(offline: Bool, setup: Setup? = nil) {
        guard !busy else { return }
        let picker = NSOpenPanel()
        picker.canChooseFiles = false
        picker.canChooseDirectories = true
        picker.prompt = offline ? "Open Offline" : "Open with Provider"
        picker.message = offline
            ? "Offline uses the local test provider and separate desktop history."
            : "Rexy will use \(setup?.profile.provider.name ?? "your configured provider"). Messages and project context may leave your Mac."
        guard picker.runModal() == .OK, let url = picker.url else { return }
        openProject(url, offline: offline, setup: setup)
    }

    func reconnect(to id: String? = nil) {
        guard disconnected, let root else { return }
        if historyRecovery != nil {
            if let id, id != sessionID { openUsingConnection(root, requested: id) }
            else { setupProvider(for: root) }
            return
        }
        openProject(root, offline: offline, requested: id ?? sessionID, retry: true)
    }

    func openProject(_ folder: URL, offline: Bool, setup: Setup? = nil, requested: String? = nil,
                     retry: Bool = false, showReview: Bool = false, moving: Bool = false, local: Bool = false,
                     showFiles: Bool = false, library: LibrarySwitch? = nil, removing: URL? = nil) {
        guard !busy else { return }
        let url = Workspace.projectRoot(folder)
        let profile = retry ? activeProfile : setup?.profile
        let sameFolder = url.path == root?.path
        let historySlot = profile.flatMap { profile in
            if moving && !localDraft { return historyConnection ?? profile.connection }
            if let reviewTarget, reviewTarget.session == requested { return reviewTarget.connection ?? profile.connection }
            return projectHistory(folder, project: url).connection ?? profile.connection
        }
        let sameProject = sameFolder && self.offline == offline && historyConnection == historySlot
        let nextConnection = historySlot ?? (offline ? "offline" : "configured")
        let switching = activeConnection != profile?.connection
        if let running = serverInUse(at: url, connection: nextConnection), running.providerSlot != profile?.connection {
            error = "Finish work in this project before switching providers."
            return
        }
        if sameProject && switching && (paused || stopping || !waiting.isEmpty) {
            error = "Finish pending work before switching providers."
            return
        }
        if moving && (generating || paused || stopping) {
            error = "Finish this request before moving the conversation."
            return
        }
        let projectConnection = sameFolder ? connectionKey : projects[url.path]?.connectionKey
        let replacingServer = retry || (sameProject && (switching || setup?.selected.isEmpty == false))
        if hasWorkRunning(in: url) && (replacingServer || projectConnection != nextConnection) {
            error = "Finish work in this project before changing its connection."
            return
        }
        if sameProject && !switching && (setup == nil || setup?.selected == "") && !disconnected && !retry {
            localDraft = local
            adoptLinkedHistory(folder, project: url)
            if let requested {
                select(requested, showReview: showReview, library: library)
            } else if let history = projects[url.path], let sessionID,
                      history.hidden.contains(sessionID) || history.archived.contains(sessionID) || history.relocated?.contains(sessionID) == true {
                let connection = historyConnection ?? (offline ? "offline" : "configured")
                select(history.preferredSession(in: sessions, connection: connection) ?? UUID().uuidString)
            }
            return
        }
        if (!sameProject || switching) && editor != nil {
            error = "Finish editing the note before switching conversations."
            return
        }
        tabs.cancelLookup()
        tabs.appWindow.stop()
        connecting = true
        Task {
            let opening = DesktopTelemetry.begin(.projectOpen)
            defer {
                connecting = false
                opening?.end([.cancelled: root == url ? 0 : 1])
            }
            var candidate: Workspace?
            let running = serverInUse(at: url, connection: nextConnection)
            openingServer = running
            defer { openingServer = nil }
            do {
                let binary = try serverURL()
                if isChats(url) {
                    try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true,
                                                            attributes: [.posixPermissions: 0o700])
                }
                var state = try sessionsDirectory()
                if let historySlot {
                    _ = try ProviderProfile.parseSlot(historySlot)
                    state.appendPathComponent(historySlot, isDirectory: true)
                    if (try? state.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink) == true {
                        throw ClientError("Cannot open a linked history folder.")
                    }
                }
                // Two servers cannot own the same project database. Release that lock only
                // for a reconnect, and restore the old session if the replacement fails.
                if sameProject {
                    saveTabs()
                    stream?.cancel()
                    await workspace?.close()
                    workspace = nil
                }
                var initial: Initial
                let server: Workspace
                do {
                    if let running, !sameProject {
                        server = running
                    } else {
                        server = try await Workspace.connect(
                            binary: binary, root: url, state: state, offline: offline, profile: profile, chatOnly: isChats(url)
                        )
                        candidate = server
                    }
                    var history = projectHistory(folder, project: url)
                    if let saved = savedDrafts[draftKey(url, nextConnection)] {
                        history.connection = nextConnection
                        history.lastSession = saved.lastSession
                    }
                    let selected = setup?.selected.isEmpty == false ? setup?.selected : nil
                    // An unsent chat has no archived messages to carry its manual title.
                    let title = moving ? sessions.first(where: { $0.id == sessionID })?.title : nil
                    initial = try await prepare(server, offline: offline, selected: selected, session: requested,
                                                history: history, connection: historySlot, movedTitle: title,
                                                project: moving ? nil : url, parent: opening)
                    if moving, let choices = catalog?.choices, let incoming = initial.catalog?.choices,
                       incoming.current != choices.current || incoming.currentEffort != choices.currentEffort,
                       let entry = modelOptions.first(where: {
                           $0.id == choices.current && $0.connection == choices.currentConnection
                       }) {
                        initial.catalog = try await server.selectModel(entry, in: initial.session, effort: choices.currentEffort)
                    }
                } catch {
                    await candidate?.close()
                    candidate = nil
                    if sameProject, !disconnected, let sessionID {
                        let restored = try await Workspace.connect(
                            binary: binary, root: url, state: state, offline: offline, profile: activeProfile, chatOnly: isChats(url)
                        )
                        candidate = restored
                        let original = try await prepare(restored, offline: offline, session: sessionID)
                        replaceProvider(on: restored, initial: original)
                        candidate = nil
                    }
                    throw error
                }
                if moving {
                    try await saveMove(to: initial.session, connection: nextConnection)
                }
                let previous = workspace
                stream?.cancel()
                if !sameProject && !moving { leaveChat() }
                let preserveChat = sameProject && sessionID == initial.session && !disconnected && library == nil
                if sameProject {
                    if sessionID != initial.session { editor = nil }
                    if !preserveChat { keepDraft() }
                } else {
                    switchDrafts(to: url, connection: nextConnection, movingTo: moving ? initial.session : nil)
                }
                if !retry { localDraft = local }
                self.offline = offline
                historyConnection = historySlot
                historyRecovery = nil
                activeProfile = profile
                provider = profile?.provider
                if !retry { providerModels = setup?.models ?? [] }
                adoptLinkedHistory(folder, project: url)
                if preserveChat {
                    replaceProvider(on: server, initial: initial)
                } else {
                    install(server, root: url, initial: initial, library: library, parent: opening)
                    if let removing, isChats(url) { unregisterProject(removing) }
                }
                if sameProject && requested == initial.session && setup?.selected.isEmpty == false {
                    composerRequest = UUID()
                }
                if showFiles { browseProjectFiles() }
                if moving { checkpointDrafts() }
                if showReview { showEdits() }
                if let previous { await releaseIfIdle(previous) }
                if local && !moving && !retry {
                    // Finish installing the saved draft before transferring it.
                    // openProject's defer releases the connection lock first.
                    Task { self.connectUnassignedDraft(in: url, id: initial.session) }
                }
            } catch {
                await candidate?.close()
                openingServer = nil
                if let running { await releaseIfIdle(running) }
                if workspace == nil, sessionID != nil { connectionIssue = error.localizedDescription }
                self.error = error.localizedDescription
            }
        }
    }

    // Use the same owner-checked, read-only path as conversation search.
    // Wait for the complete transcript before leaving the current workspace.
    func showLocalHistory(_ url: URL, storage: String, id: String, slot: String, reason: String) async {
        guard editor == nil, !hasWorkRunning(in: url) else {
            error = "Finish pending work before opening saved history."
            return
        }
        do {
            _ = try ProviderProfile.parseSlot(storage)
            let history = DesktopTelemetry.begin(.history)
            var saved = Transcript()
            defer { history?.end([.rows: saved.rows.count]) }
            repeat {
                let page = try await StoredMessages.read(binary: serverURL(), sessions: sessionsDirectory(),
                                                         project: url, connection: storage, id: id, after: saved.cursor)
                saved.receiveHistory(page)
                if !page.more { break }
            } while true
            let previousServer = workspace
            stream?.cancel()
            saveTabs()
            if url == root && connectionKey == storage {
                keepDraft()
            } else {
                leaveChat()
                switchDrafts(to: url, connection: storage, movingTo: nil)
            }
            workspace = nil
            historyConnection = storage
            activeProfile = nil
            providerModels = []
            provider = (try? ProviderProfile.parseSlot(slot))?.provider
            historyRecovery = (slot, reason)
            offline = false
            localDraft = false
            root = url
            repository = nil
            pendingReviews = nil
            activate(Initial(session: id, sessions: [], catalog: nil, access: .readOnly), on: nil)
            transcript = saved
            loadingTranscript = false
            projects[url.path]?.lastSession = id
            if let previousServer { await releaseIfIdle(previousServer) }
        } catch { self.error = error.localizedDescription }
    }

    private struct Initial {
        let session: String
        let sessions: [Session]
        var catalog: ModelCatalog?
        let access: FileAccess
    }

    private func prepare(_ server: Workspace, offline: Bool, selected: String? = nil,
                         session: String? = nil, history: ProjectHistory = ProjectHistory(),
                         connection: String? = nil, movedTitle: String? = nil,
                         project: URL? = nil, parent: DesktopSpan? = nil) async throws -> Initial {
        let span = DesktopTelemetry.begin(.chatPrepare, parent: parent)
        defer { span?.finish(failed: true) }
        var id: String
        if let session {
            id = session
        } else {
            let key = connection ?? (offline ? "offline" : "configured")
            id = history.preferredSession(in: try await server.sessions(), connection: key) ?? UUID().uuidString
        }
        let defaultAccess: FileAccess
        if let project, !isChats(project), !history.isIncoming(id) {
            defaultAccess = history.newChatAccess(in: project)
        } else {
            defaultAccess = .readOnly
        }
        let access = try await server.open(id, defaultAccess: defaultAccess)
        if let title = movedTitle ?? history.pendingTitle(id, connection: connection ?? (offline ? "offline" : "configured")) {
            try await server.rename(id, title: title)
        }
        var snapshot = offline ? nil : try await server.catalog(id)
        // A saved model can be pinned to the previous account. Resolve the
        // new server's own connection even when both accounts use the same ID.
        if let selected, let choices = snapshot?.choices,
           choices.current != selected || !choices.models.contains(where: { $0.connection == choices.currentConnection }) {
            guard let entry = choices.models.first(where: { $0.id == selected }) else {
                throw ClientError("This model is unavailable. Choose a different model.")
            }
            snapshot = try await server.selectModel(entry, in: id)
            guard snapshot?.choices.current == selected else {
                throw ClientError("Rexy couldn’t confirm the requested model. Reconnect the provider.")
            }
        }
        let sessions = try await server.sessions()
        span?.finish(rows: sessions.count)
        return Initial(session: id, sessions: sessions, catalog: snapshot, access: access)
    }

    private func install(_ server: Workspace, root url: URL, initial: Initial, library: LibrarySwitch? = nil,
                         parent: DesktopSpan? = nil) {
        workspace = server
        root = url
        repository = nil
        recent = [url] + recent.filter { $0.path != url.path }
        activate(initial, on: server, library: library, parent: parent)
    }

    func browseProjectFiles() {
        guard hasProject else { return }
        revealWorkspace()
        tabs.show(.files(nil))
    }

    func resume(_ server: Workspace, root url: URL) async {
        do {
            let project = Workspace.projectRoot(url)
            let initial = try await prepare(server, offline: offline, history: projectHistory(url, project: project),
                                            connection: historyConnection, project: project)
            install(server, root: project, initial: initial)
        } catch { self.error = error.localizedDescription }
    }

    func refreshModels() {
        guard !disconnected, let workspace, let sessionID, !offline, !busy, !refreshing else { return }
        modelRefresh = Task { [weak self, profile = activeProfile] in
            defer { if !Task.isCancelled { self?.modelRefresh = nil } }
            do {
                if let profile {
                    guard let binary = try self?.serverURL() else { return }
                    let list = try await profile.models(binary: binary)
                    try Task.checkCancellation()
                    let snapshot = try await workspace.catalog(sessionID)
                    guard !Task.isCancelled, let self, self.workspace === workspace, self.sessionID == sessionID else { return }
                    providerModels = list
                    catalog = snapshot
                    return
                }
                for step in 0..<90 {
                    let result = try await workspace.catalog(sessionID, refresh: step == 0 ? true : nil)
                    guard !Task.isCancelled, self?.workspace === workspace, self?.sessionID == sessionID else { return }
                    self?.catalog = result
                    if !result.pending { return }
                    try await Task.sleep(for: .milliseconds(500))
                }
                throw ClientError("Model lookup timed out. Try refreshing again.")
            } catch {
                if !Task.isCancelled, self?.workspace === workspace, self?.sessionID == sessionID {
                    self?.error = error.localizedDescription
                }
            }
        }
    }

    private func cancelModelRefresh() {
        modelRefresh?.cancel()
        modelRefresh = nil
    }

    func chooseModel(_ entry: ModelCatalog.Entry, effort: String? = nil) {
        guard !disconnected, let workspace, let sessionID, !offline, !busy, !refreshing,
              !generating, !paused, waiting.isEmpty,
              catalog?.choices.selectable == true, modelOptions.contains(entry) else { return }
        changingModel = true
        Task {
            defer { changingModel = false }
            do { catalog = try await workspace.selectModel(entry, in: sessionID, effort: effort) }
            catch {
                catalog = try? await workspace.catalog(sessionID)
                self.error = error.localizedDescription
            }
        }
    }

    func sessionsDirectory() throws -> URL {
        if let sessionsOverride { return sessionsOverride }
        return try Self.support().appendingPathComponent("Sessions", isDirectory: true)
    }

    func serverURL() throws -> URL {
        if let serverOverride { return serverOverride }
        let bundled = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/rexy-server")
        if FileManager.default.isExecutableFile(atPath: bundled.path) {
            let checker = bundled.deletingLastPathComponent().appendingPathComponent("rexy-task-checker")
            guard FileManager.default.isExecutableFile(atPath: checker.path) else {
                throw ClientError("Rexy’s task checker is missing. Rebuild the app with desktop/macos/build.sh.")
            }
            return bundled
        }
        if let path = ProcessInfo.processInfo.environment["REXY_DESKTOP_SERVER"], path.hasPrefix("/") {
            return URL(fileURLWithPath: path)
        }
        throw ClientError("Build the app bundle or set REXY_DESKTOP_SERVER to the matching executable.")
    }

    func tabKey(_ id: String, project: String, connection: String) -> String {
        "desktop.tabs." + project + "." + connection + "." + id
    }

    private func tabKey(_ id: String) -> String {
        tabKey(id, project: root?.path ?? "", connection: historyConnection ?? (offline ? "offline" : "configured"))
    }

    func saveTabs() {
        guard let root, let sessionID else { return }
        let key = tabKey(sessionID)
        tabs.save(key: key, root: root)
        historyDefaults.set(layout == .chat, forKey: key + ".hidden")
        historyDefaults.set(layout == .workspace, forKey: key + ".expanded")
        if !previous.isEmpty { historyDefaults.set(includePrevious, forKey: key + ".include") }
    }

    private func switchDrafts(to url: URL, connection: String, movingTo destination: String?) {
        saveTabs()
        keepDraft()
        var carried: Draft?
        if destination != nil, let sessionID, let root {
            carried = drafts.removeValue(forKey: sessionID)
            if root != url { carried?.tabs.leaveProject() }
            if projects[root.path]?.relocated == nil { projects[root.path]?.relocated = [] }
            projects[root.path]?.relocated?.insert(sessionID)
            projects[url.path]?.collapsed = false
            if projects[root.path]?.pinned.remove(sessionID) != nil, let destination {
                projects[url.path, default: ProjectHistory()].pinned.insert(destination)
            }
        }
        let retained = drafts.filter { id, draft in
            if draft.unsent || draft.tabs.hasTerminal { return true }
            guard let root else { return false }
            return monitors[SidebarChat(url: root, id: id, connection: connectionKey)] != nil
        }
        for (id, draft) in drafts where retained[id] == nil { draft.tabs.shutDown() }
        if let root, pristine, let sessionID {
            projects[root.path]?.rows.removeAll { $0.id == sessionID }
        }
        if let root, !retained.isEmpty {
            savedDrafts[draftKey(root, connectionKey)] = SavedDrafts(lastSession: sessionID, conversations: retained)
        }
        drafts = savedDrafts.removeValue(forKey: draftKey(url, connection))?.conversations ?? [:]
        if localDraft, root == url, destination != nil, connection != connectionKey {
            keepUnconnectedDrafts(in: url, connection: connection)
        }
        if let destination, let carried {
            let notes = root == url ? carried.annotations : carried.annotations.map { $0.leavingProject() }
            drafts[destination] = Draft(reviewCount: 0, text: carried.text, annotations: notes,
                                        tabs: carried.tabs, options: carried.options, suggestActions: carried.suggestActions, pending: nil,
                                        includePrevious: carried.includePrevious)
        }
    }

    /// On first setup, keep sibling drafts visible without submitting or opening them.
    /// Never import an offline test conversation or a different provider's history.
    private func keepUnconnectedDrafts(in url: URL, connection: String) {
        guard var history = projects[url.path], history.localOnly == true else { return }
        let source = draftKey(url, connectionKey)
        let target = draftKey(url, connection)
        let candidates = history.rows.filter { row in
            row.id != sessionID && row.activity == nil &&
            !history.hidden.contains(row.id) && history.relocated?.contains(row.id) != true &&
            !history.isIncoming(row.id) && history.movedTitles?[row.id] == nil
        }
        history.connection = connection
        for row in candidates.reversed() {
            let id = UUID().uuidString
            let old = tabKey(row.id, project: url.path, connection: connectionKey)
            let new = tabKey(id, project: url.path, connection: connection)
            if let local = savedDrafts[source]?.conversations.removeValue(forKey: row.id) {
                drafts[id] = local
                local.tabs.save(key: new, root: url)
            } else if let disk = restored.conversations[source]?.removeValue(forKey: row.id) {
                restored.conversations[target, default: [:]][id] = disk
                if UserDefaults.standard.object(forKey: "desktop.saveTabs") as? Bool != false,
                   let tabs = UserDefaults.standard.data(forKey: old) {
                    UserDefaults.standard.set(tabs, forKey: new)
                }
            } else { continue }
            history.receive(row, as: id)
            if history.pinned.remove(row.id) != nil { history.pinned.insert(id) }
            if history.archived.remove(row.id) != nil { history.archived.insert(id) }
            history.relocated?.insert(row.id)
        }
        projects[url.path] = history
    }

    private func keepDraft() {
        guard let sessionID else { return }
        tabs.cancelLookup()
        drafts[sessionID] = Draft(reviewCount: review.pending, text: draft, annotations: annotations, tabs: tabs, options: options,
                                  suggestActions: suggestActions, pending: pending, includePrevious: includePrevious)
    }

    func select(_ id: String, showReview: Bool = false, library: LibrarySwitch? = nil) {
        guard !libraryEditing else { return }
        if library == nil {
            leaveSearch()
            showingLibrary = false
        }
        if let root, let item = projects[root.path], historyConnection != nil,
           id != sessionID, let slot = desiredSlot(in: item, for: id), slot != activeConnection {
            openUsingConnection(root, requested: id, showReview: showReview, library: library)
            return
        }
        if disconnected {
            reconnect(to: id)
            return
        }
        guard let workspace, !busy, id != sessionID else { return }
        let switching = DesktopTelemetry.begin(.chatSwitch)
        // Keep the outgoing layout intact until both preparation and save finish.
        tabs.cancelLookup()
        tabs.appWindow.stop()
        connecting = true
        Task {
            defer { connecting = false }
            do {
                let initial = try await prepare(workspace, offline: offline, session: id,
                                                history: root.flatMap { projects[$0.path] } ?? ProjectHistory(),
                                                connection: historyConnection, project: root, parent: switching)
                stream?.cancel()
                editor = nil
                saveTabs()
                keepDraft()
                leaveChat()
                // Keep the old pane intact if opening fails. Never reopen Library after a user exit.
                activate(initial, on: workspace, library: library, parent: switching)
                if showReview { showEdits() }
                switching?.finish()
            } catch {
                switching?.finish(failed: true)
                self.error = error.localizedDescription
            }
        }
    }

    private func activate(_ initial: Initial, on server: Workspace?, library: LibrarySwitch? = nil,
                          parent: DesktopSpan? = nil) {
        let span = DesktopTelemetry.begin(.chatActivate, parent: parent)
        defer { span?.finish(rows: initial.sessions.count) }
        waiting = []
        queueVersion = UUID()
        cancelModelRefresh()
        let id = initial.session
        workspacePicker = nil
        fileImport = nil
        if messageLocation?.session != id || messageLocation?.project != root?.path { messageLocation = nil }
        switch library {
        case .ask(let next, _):
            next.configure(in: historyDefaults, key: knowledgeKey(next.chat))
            discussion = next
        case .close: discussion = nil
        case nil:
            discussion = nil
            showingLibrary = false
        }
        sessionID = nil
        sessions = initial.sessions
        catalog = initial.catalog
        connectionIssue = historyRecovery?.reason
        error = archiveUnreadable ? "Couldn’t restore local drafts. The saved copy is unchanged." : nil
        progress = nil
        stopping = false
        generatingReply = false
        paused = false
        replyCache.reset()
        loadingTranscript = true
        transcript = Transcript()
        review = ReviewModel()
        review.access = initial.access
        proposing = false
        let saved = drafts.removeValue(forKey: id)
        let disk = root.flatMap { restored.conversations[draftKey($0, connectionKey)]?.removeValue(forKey: id) }
        let content = saved?.content ?? disk
        options = content?.options ?? ComposerOptions(goal: historyDefaults.string(forKey: tabKey(id) + ".goal") ?? "")
        if !options.goal.isEmpty { historyDefaults.set(options.goal, forKey: tabKey(id) + ".goal") }
        suggestActions = content?.suggestActions ?? false
        pending = saved?.pending
        draft = content?.text ?? ""
        if case .ask(_, let attachment?) = library {
            annotations = [attachment]
        } else {
            annotations = content?.annotations ?? []
        }
        tabs.appWindow.stop()
        tabs = saved?.tabs ?? WorkspaceTabs()
        if saved == nil, let root { tabs.restore(key: tabKey(id), root: root) }
        let key = tabKey(id)
        if tabs.items.isEmpty || historyDefaults.bool(forKey: key + ".hidden") {
            layout = .chat
        } else {
            let revealChat = messageLocation != nil || attachmentSearch?.chat.id == id
            layout = !revealChat && historyDefaults.bool(forKey: key + ".expanded") ? .workspace : .split
        }
        previous = []
        do { previous = try earlierChats(id) }
        catch { self.error = "Unable to load previous messages. " + error.localizedDescription }
        includePrevious = content?.includePrevious ?? historyDefaults.object(forKey: tabKey(id) + ".include") as? Bool ?? true
        sessionID = id
        refreshKnowledge()
        if let chat = activeChat {
            if work[chat] == .running { progress = RequestProgress("Checking progress") }
            takeOver(chat)
        }
        inputTokens = nil
        lastFactCount = 0
        tokenLimit = nil
        guard let server else { return }
        recordHistory()
        refreshGit()
        observe(server, session: id)
    }

    // Only the transport changed. Retain the transcript cursor, workspace,
    // draft selection and review state, including unsent revision feedback.
    private func replaceProvider(on server: Workspace, initial: Initial) {
        cancelModelRefresh()
        workspace = server
        catalog = initial.catalog
        review.access = initial.access
        sessions = initial.sessions
        error = nil
        observe(server, session: initial.session)
    }

    private func observe(_ server: Workspace, session id: String) {
        stream = Task { [weak self] in
            let replay = DesktopTelemetry.begin(.replay)
            defer { replay?.finish(failed: true) }
            var replaying = true
            var refreshSessions = false
            while !Task.isCancelled {
                do {
                    guard let cursor = self?.transcript.cursor else { return }
                    let page = try await server.events(id, after: cursor)
                    try Task.checkCancellation()
                    guard FileAccess(rawValue: page.mode ?? "") != nil else {
                        throw ClientError("Unknown file access for this conversation.")
                    }
                    if let request = page.library, let chat = self?.activeChat, chat.id == id {
                        try await self?.serveLibrary(request, chat: chat, server: server)
                        try Task.checkCancellation()
                    }
                    self?.tabs.appWindow.receiveControl(page, session: id)
                    if !replaying, let chat = self?.activeChat {
                        self?.receiveReplies(page.events, in: chat)
                    }
                    let restoredHistory = replaying && !page.more
                    if restoredHistory {
                        replaying = false
                        self?.loadingTranscript = false
                    }
                    if self?.tokenLimit != page.contextWindowTokens { self?.tokenLimit = page.contextWindowTokens }
                    if !page.more {
                        self?.generatingReply = page.generatingReply
                        if self?.paused != (page.paused == true) { self?.paused = page.paused == true }
                    }
                    if self?.transcript.cursor != page.through || self?.transcript.draft != page.draft {
                        let update = page.events.isEmpty ? nil : (replaying || restoredHistory
                            ? replay?.child(.receive) : DesktopTelemetry.begin(.receive))
                        self?.transcript.receive(page)
                        update?.finish(rows: page.events.count)
                    }
                    #if DEBUG
                    DesktopTelemetry.current?.messages.receive(page, on: server, session: id)
                    #endif
                    if restoredHistory, let self {
                        replay?.end([.rows: self.transcript.rows.count])
                        for tab in self.tabs.items {
                            if case .reading(let location) = tab.content {
                                location.restoreTitle(from: self.transcript.rows)
                            }
                        }
                    }
                    if restoredHistory || (!replaying && page.events.contains(where: { $0.kind == "user" })) {
                        self?.recordHistory()
                    }
                    if let self {
                        if !page.more {
                            let current = RequestProgress(page: page, transcript: self.transcript)
                            if self.progress != current { self.progress = current }
                        }
                        if !page.more, self.stopping && self.progress == nil { self.stopping = false }
                        let previous = self.review.items
                        self.review.receive(page, messages: self.transcript.messages, session: id, on: server)
                        self.observeApplications()
                        if previous != self.review.items {
                            if previous.isEmpty && !self.review.items.isEmpty {
                                self.review.section = .edits
                            }
                            self.refreshGit()
                        }
                    }
                    if !page.more, let self {
                        let version = self.queueVersion
                        if (page.conversation?.waiting ?? 0) > 0 || !self.waiting.isEmpty {
                            let messages = try await server.queue(id)
                            try Task.checkCancellation()
                            if version == self.queueVersion && messages != self.waiting { self.waiting = messages }
                        }
                    }
                    // A replay can span many pages. Refresh the session list and
                    // usage once, even when the last page itself is empty.
                    if page.events.contains(where: { $0.kind == "ended" || $0.kind == "assistant" }) {
                        refreshSessions = true
                    }
                    if refreshSessions && !page.more {
                        if let self, !self.sending, self.progress == nil, let chat = self.activeChat,
                           self.libraryGrants[chat] != nil {
                            self.libraryGrants[chat] = nil
                        }
                        refreshSessions = false
                        let refresh = DesktopTelemetry.begin(.chatRefresh)
                        let refreshed = try? await server.sessions()
                        refresh?.finish(failed: refreshed == nil, rows: refreshed?.count)
                        if !Task.isCancelled, let refreshed, self?.sessions != refreshed {
                            self?.sessions = refreshed
                        }
                        if !Task.isCancelled, self?.offline == false {
                            let usage = try? await server.latestContext(id)
                            if !Task.isCancelled {
                                self?.inputTokens = usage?.inputTokens
                                self?.lastFactCount = usage?.memory ?? 0
                            }
                        }
                    }
                    if !page.more, !Task.isCancelled {
                        let elapsed = self?.lastAdmission?.duration(to: .now) ?? .seconds(1)
                        let delay = page.nextPoll(afterAdmission: elapsed)
                        let wait = Task<Void, Never> { try? await Task.sleep(for: delay) }
                        self?.pollDelay = wait
                        await withTaskCancellationHandler { await wait.value } onCancel: { wait.cancel() }
                    }
                } catch {
                    guard !Task.isCancelled else { return }
                    self?.cancelModelRefresh()
                    self?.waiting = []
                    self?.connectionIssue = error.localizedDescription
                    self?.progress = nil
                    self?.stopping = false
                    self?.paused = false
                    self?.tabs.appWindow.stop()
                    self?.revealConversation()
                    return
                }
            }
        }
    }

    func revealConversation() {
        leaveSearch()
        if layout == .workspace { layout = .split }
    }

    func showNotes() {
        review.showingDraft = true
    }

    private func revealProposals() {
        review.showingDraft = false
        revealWorkspace()
        tabs.patch = nil
        tabs.show(.changes)
        review.section = .edits
    }

    func showEdits(_ edit: EditSummary? = nil, line: Int? = nil) {
        guard !disconnected, let sessionID, let workspace else { return }
        revealProposals()
        if let edit {
            review.select(edit, session: sessionID, on: workspace, line: line)
        } else if review.current?.state != .pending, let pending = review.items.first(where: { $0.state == .pending }) {
            review.select(pending, session: sessionID, on: workspace)
        }
    }

    func linkEdits(_ message: Event) async {
        guard !disconnected, let sessionID, let workspace else { return }
        await review.link(message, session: sessionID, on: workspace)
    }

    private func sourceRequest(for edit: EditSummary) -> String? {
        guard let source = review.sources[edit.id] else { return nil }
        return transcript.messages.first(where: { $0.sequence == source })?.messageId
    }

    func previewTab(for edit: EditSummary) -> WorkspaceTab? {
        guard let request = sourceRequest(for: edit) else { return nil }
        return tabs.previewTab(for: request)
    }

    // The source message may be outside the visible transcript. Only use server-confirmed links.
    func linkPreview(for edit: EditSummary) async {
        guard !disconnected, let sessionID, let workspace else { return }
        let review = review
        for message in transcript.messages.reversed() {
            guard !Task.isCancelled, self.review === review, review.sources[edit.id] == nil else { return }
            guard message.kind == "user", let request = message.messageId,
                  tabs.previewTab(for: request) != nil else { continue }
            await review.link(message, session: sessionID, on: workspace)
        }
    }

    func decide(_ snapshot: ReviewedEdit, approve: Bool) async {
        guard !disconnected, let workspace, snapshot.session == sessionID, !connecting, !sending,
              review.canDecide(snapshot, approve: approve) else { return }
        if approve { tabs.prepareProjectPreview(origin: previewURL) }
        await review.decide(snapshot, approve: approve, on: workspace)
        observeApplications()
        refreshGit()
    }

    func showChanges() {
        if review.pending > 0 {
            showEdits()
        } else {
            revealProposals()
            review.section = review.items.contains { $0.state == .applied } ? .summary : .edits
        }
    }

    // When review is hidden the persistent chat button owns the only pending
    // proposal. Multiple proposals still need their individual transcript links.
    var singleReviewLink: EditSummary? {
        guard !disconnected, visibleEditID == nil, review.pending == 1 else { return nil }
        return review.items.first { $0.state == .pending }
    }

    var visibleEditID: Int64? {
        guard layout != .chat, tabs.active.isChanges,
              tabs.patch == nil, review.section == .edits else { return nil }
        return review.current?.id
    }

    private func observeApplications() {
        guard review.newApplications() else { return }
        review.changedOutside.removeAll()
        diskRevision = UUID()
        review.update = UUID()
        tabs.refreshProjectPreview(origin: previewURL, notes: annotations)
    }

    var canUndoEdit: Bool {
        hasProject && !busy && !generating && !paused && !disconnected && review.access != .readOnly
    }

    func undoEdit(_ target: UndoTarget) {
        guard canUndoEdit, let sessionID, let workspace else { return }
        let review = review
        tabs.prepareProjectPreview(origin: previewURL)
        review.reversing = true
        error = nil
        Task {
            defer { review.reversing = false }
            do {
                let id = try await workspace.undo(target, in: sessionID)
                let page = try await workspace.events(sessionID, after: transcript.cursor)
                guard self.review === review else { return }
                review.receive(page, messages: transcript.messages, session: sessionID, on: workspace)
                observeApplications()
                refreshGit()
                guard let edit = review.items.first(where: { $0.id == id }) else {
                    throw ClientError("Check Changes before retrying. The result is unavailable.")
                }
                if edit.state == .pending { showEdits(edit) }
                else if edit.state != .applied { throw ClientError("Check the current file before undoing this edit.") }
                else if review.section == .edits { review.select(edit, session: sessionID, on: workspace) }
            } catch {
                guard self.review === review else { return }
                review.update = UUID()
                self.error = error.localizedDescription
            }
        }
    }

    func reviseWaiting(_ item: Workspace.WaitingMessage, text: String?) async throws {
        guard let workspace, let sessionID, !busy, !disconnected, waiting.contains(item) else {
            throw ClientError("This message has already started or changed.")
        }
        sending = true
        defer { sending = false }
        let result = try await workspace.revise(item, in: sessionID, text: text)
        queueVersion = UUID()
        waiting = result
    }

    func resumeGeneration() {
        let failure = providerFailure
        guard !disconnected, let workspace, let sessionID, paused || failure != nil, !busy else { return }
        sending = true
        error = nil
        Task {
            defer { sending = false }
            do {
                guard try await workspace.resume(sessionID) else {
                    error = "Rexy could not resume this request. Check the conversation status."
                    return
                }
                if let failure { transcript.didRetry(failure.sequence) }
                paused = false
                progress = RequestProgress("Waiting to resume")
                composerRequest = UUID()
            } catch { self.error = error.localizedDescription }
        }
    }

    var canRequestControls: Bool {
        !offline && !localDraft && !disconnected && !busy && !generating && !paused && !stopping
            && catalog != nil && sessionID != nil && !tabs.hasUnfinishedNote
    }

    func requestControls(_ text: String) {
        let window = tabs.appWindow
        guard canRequestControls, let workspace, let sessionID, window.control == nil,
              !window.selectedItems.isEmpty, window.selectedItems.allSatisfy({ $0.available && $0.target != nil }),
              !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        let items = window.selectedItems
        let selection = items.enumerated().map { "\($0.offset + 1). \($0.element.summary)" }.joined(separator: "\n")
        guard let prompt = try? Prompt("\(text)\n\nApp Window\n\(selection)") else {
            window.issue = "Shorten the request and try again."
            return
        }
        let request = WindowControlRequest(workspace: workspace, session: sessionID, prompt: prompt, items: items,
                                           surface: window.surfaceID)
        window.begin(request)
        sending = true
        Task {
            defer { sending = false }
            do {
                for item in items where item.role == .text {
                    guard window.control === request else { return }
                    guard let digest = await MacControl.fingerprint(item) else {
                        throw ClientError("Cannot verify this field. Inspect again.")
                    }
                    request.fingerprints[item.id] = digest
                }
                guard window.control === request else { return }
                try await workspace.requestControls(prompt, roles: items.map(\.role), in: sessionID)
                guard window.control === request else { request.cancel(); return }
                progress = progress ?? RequestProgress("Waiting for Rexy")
            } catch {
                guard window.control === request else { return }
                window.resume()
                window.issue = error.localizedDescription
            }
        }
    }

    func pauseGeneration() {
        guard !disconnected, generating, !stopping, let workspace, let sessionID else { return }
        if tabs.appWindow.control != nil { tabs.appWindow.resume() }
        if let activeChat { libraryGrants[activeChat] = nil }
        stopping = true
        Task {
            do {
                // A receipt only acknowledges the request. The events page owns pause state.
                let accepted = try await workspace.interrupt(sessionID)
                guard self.workspace === workspace, self.sessionID == sessionID else { return }
                if !accepted { stopping = false }
            } catch {
                guard self.workspace === workspace, self.sessionID == sessionID else { return }
                stopping = false
                self.error = error.localizedDescription
            }
        }
    }

    var latestDiscussion: Discussion? {
        guard hasProject, review.access != .editFiles, !offline, !localDraft, let sessionID else { return nil }
        if transcript.messages.isEmpty {
            guard includePrevious, let chat = previous.last, isChats(URL(fileURLWithPath: chat.path)),
                  let text = chat.lastExchange(in: continuation) else { return nil }
            return Discussion(id: sessionID, source: .moved(chat: chat.id), text: text)
        }
        guard let last = transcript.rows.indices.last,
              transcript.rows[last].first.kind == "assistant",
              let request = ConversationRow.reviewRequest(at: last, in: transcript.rows),
              let messageId = request.messageId, let text = request.text,
              review.linkedEdits(for: request.sequence).isEmpty,
              ReviewRequest.caption(text, offline: false) == nil else { return nil }
        return Discussion(id: sessionID, source: .current(sequence: request.sequence, messageId: messageId),
                          text: DesktopAction.userText(text))
    }

    func prepareChanges(from discussion: Discussion, feedback: String) throws -> Prompt {
        guard !paused, !generating, latestDiscussion == discussion else {
            throw ClientError("Open the latest reply to prepare changes.")
        }
        return try ReviewRequest.prepare(request: discussion.request, feedback: feedback)
    }

    enum Delivery {
        case message, steer, later

        static func onReturn(generating: Bool, paused: Bool, pausing: Bool) -> Self? {
            guard !pausing else { return nil }
            if paused { return .steer }
            return generating ? .later : .message
        }
    }

    private func pauseReply(on server: Workspace, session: String, after cursor: Int64) async throws {
        let changed = ClientError("The request changed. Your correction is still in the composer.")
        guard workspace === server, sessionID == session, transcript.cursor == cursor,
              try await server.interrupt(session) else { throw changed }
        // The pause flag can precede cancellation of the provider stream.
        // Wait for the existing event reader to see this run's suspension.
        let deadline = ContinuousClock.now + .seconds(8)
        while ContinuousClock.now < deadline {
            guard workspace === server, sessionID == session, !disconnected else { throw changed }
            switch SteeringCheckpoint.check(transcript, after: cursor, paused: paused) {
            case .changed: throw changed
            case .ready: return
            case .waiting: break
            }
            try await Task.sleep(for: .milliseconds(50))
        }
        throw ClientError("Rexy couldn’t confirm the pause. Your correction is still in the composer.")
    }

    var returnAction: Delivery? {
        Delivery.onReturn(generating: generating, paused: paused, pausing: stopping)
    }

    func send(delivery: Delivery = .message, proposal: Prompt? = nil, revising revision: EditSummary? = nil,
              previous: Discussion? = nil, feedback: String = "", includeDraft: Bool = false) {
        guard !disconnected, let workspace, let sessionID, !busy, !stopping else { return }
        guard !hasUnresolvedFiles else { openChatFiles(); return }
        switch delivery {
        case .message: guard !generating, !paused else { return }
        case .steer: guard (generating || paused), proposal == nil else { return }
        case .later: guard generating, !paused, proposal == nil else { return }
        }
        // Ordinary session.send steers between tool steps, but would let a
        // streaming model finish the obsolete reply before seeing the correction.
        let interruptReply = delivery == .steer && !paused && generatingReply && tabs.appWindow.control == nil
        let redirect = paused || interruptReply
        if localDraft { setupProvider(for: root); return }
        if proposal != nil && !hasProject {
            error = "Move this chat to a project before requesting changes."
            return
        }
        guard !tabs.hasUnfinishedNote else {
            error = "Save or cancel the open page note before sending."
            return
        }
        if let previous {
            guard revision == nil, let expected = try? prepareChanges(from: previous, feedback: feedback),
                  expected.text == proposal?.text else {
                error = "The conversation changed. Reopen the last reply before preparing changes."
                return
            }
        }
        let submitted: [Annotation]
        if let revision {
            let input = revisionInput(for: revision, feedback: feedback, includeDraft: includeDraft)
            submitted = input.notes
            guard revisionIssue(for: revision) == nil,
                  let expected = try? ReviewRequest.revision(of: revision, feedback: input.message),
                  expected.text == proposal?.text else {
                error = "Check the selected proposal and feedback before sending."
                return
            }
        } else {
            submitted = previous == nil ? annotations : []
        }
        guard offline || catalog != nil else {
            error = "Refresh models or reconnect before sending."
            return
        }
        let prompt: Prompt
        do {
            let images = submitted.compactMap(\.image)
            if !images.isEmpty && !canSendImages {
                throw ClientError("Choose an image-capable ChatGPT or OpenAI model or remove the images.")
            }
            if proposal == nil { try checkKnowledge() }
            let input = try Prompt(proposal?.text ?? outgoingText, images: images)
            if let pending, pending.text == input.text, pending.images == images {
                prompt = pending
            } else {
                prompt = input
            }
        } catch {
            self.error = error.localizedDescription
            return
        }

        #if DEBUG
        let trace = DesktopTelemetry.begin(.message)
        let preparation = trace?.child(.prepareMessage)
        #endif
        let citations = proposal == nil ? includedCitations : []
        let pages = proposal == nil ? includedPages : []
        let destination = activeChat
        let original = previous?.messageId ?? revision.flatMap { sourceRequest(for: $0) }
        if tabs.appWindow.control != nil { tabs.appWindow.resume() }
        // Editing or queueing a follow-up must not move a reader to the bottom.
        if delivery == .message {
            messageLocation = nil
            newTurn = UUID()
        }
        if review.access == .editFiles { tabs.prepareProjectPreview(origin: previewURL) }
        pending = prompt
        sending = true
        steering = interruptReply
        let cursor = transcript.cursor
        error = nil
        Task {
            defer {
                steering = false
                sending = false
                if proposal == nil && self.sessionID == sessionID { composerRequest = UUID() }
            }
            do {
                if !citations.isEmpty {
                    guard let destination else { throw ClientError("Reopen the project chat.") }
                    try await validateNotes(citations, chat: destination, reader: workspace.projectNotes(in: sessionID))
                    try checkKnowledge()
                    guard outgoingText == prompt.text, includedCitations == citations else {
                        throw ClientError("The draft changed. Review it before sending again.")
                    }
                }
                if interruptReply {
                    try await pauseReply(on: workspace, session: sessionID, after: cursor)
                }
                let access = knowledge.access
                var grant: LibraryGrant?
                if access != .excerpts && proposal == nil {
                    guard delivery == .message, let destination, destination == activeChat,
                          destination == knowledge.chat, let index = knowledge.index, !index.groups.isEmpty,
                          outgoingText == prompt.text else { throw ClientError("Review Library access before sending.") }
                    let store = try libraryStore()
                    let enabled = enabledCollections(in: destination)
                    guard try store.collections().filter({ enabled.contains($0.id) }) == index.groups,
                          selectedSources(in: destination) == index.selection else {
                        refreshKnowledge()
                        throw ClientError("Library sources changed. Review access before sending.")
                    }
                    grant = LibraryGrant(store: store, message: prompt.id, write: access == .edit,
                                         groups: index.groups, selection: index.selection,
                                         excluded: knowledge.excluded, semantic: knowledge.meanings)
                    libraryGrants[destination] = grant
                }
                #if DEBUG
                preparation?.end()
                if let trace {
                    let registration = trace.child(.registerMessage)
                    await DesktopTelemetry.current?.messages.start(trace, message: prompt.id, on: workspace, session: sessionID)
                    registration?.end()
                }
                let admission = trace?.child(.admission)
                defer { admission?.end([.failed: 1]) }
                #endif
                try await workspace.send(prompt, to: sessionID, propose: proposal != nil, afterCurrent: delivery == .later,
                                         libraryWrite: grant?.write)
                #if DEBUG
                admission?.end()
                #endif
                if self.workspace === workspace && self.sessionID == sessionID {
                    lastAdmission = .now
                    pollDelay?.cancel()
                }
                knowledge.access = .excerpts
                if let destination {
                    saveCitations(citations, message: prompt.id, chat: destination)
                    savePages(pages, message: prompt.id, chat: destination)
                }
                if !redirect { progress = progress ?? RequestProgress("Waiting to start") }
                tabs.rememberImages(submitted, message: prompt.id)
                tabs.rememberPreview(prompt.id, annotations: submitted, revising: original)
                if proposal != nil {
                    review.requested(prompt.id, revising: revision)
                    revealProposals()
                }
                pending = nil
                if revision != nil && !includeDraft {
                    let ids = Set(submitted.map(\.id))
                    annotations.removeAll { ids.contains($0.id) }
                    checkpointDrafts()
                } else if previous == nil {
                    review.showingDraft = false
                    draft = ""
                    if proposal == nil { options.plan = false }
                    excludeSources([])
                    annotations = []
                    checkpointDrafts()
                    for item in tabs.items {
                        if case .browser(let browser) = item.content, browser.picking {
                            browser.picking = false
                        }
                    }
                }
                if review.access == .editFiles && submitted.contains(where: { $0.selection?.unit == .css }) {
                    // The draft preview has now been removed from the live DOM.
                    tabs.prepareProjectPreview(origin: previewURL)
                }
                if redirect {
                    // Admission is durable even if the wake-up fails. Never submit the correction twice.
                    guard (try? await workspace.resume(sessionID)) == true else {
                        error = "Correction saved. Check the request status before resuming."
                        return
                    }
                    paused = false
                    progress = RequestProgress("Waiting to resume")
                }
                sessions = try await workspace.sessions()
            } catch {
                #if DEBUG
                if let trace, pending?.id == prompt.id {
                    DesktopTelemetry.current?.messages.reject(prompt.id, on: workspace, session: sessionID)
                    preparation?.end([.failed: 1])
                    trace.end([.failed: 1])
                }
                #endif
                self.error = error.localizedDescription
            }
        }
    }
}

extension DesktopModel {
    private func reviewProject(_ target: PendingReview) -> URL {
        Workspace.projectRoot(URL(fileURLWithPath: target.project, isDirectory: true))
    }

    func reviewLabel(_ target: PendingReview) -> String {
        let project = reviewProject(target)
        var chat = "Chat"
        if project == root, offline == target.offline, historyConnection == target.connection,
           let row = projects[project.path]?.rows.first(where: { $0.id == target.session }) {
            chat = row.name
        }
        return "\(target.source) · \(project.lastPathComponent) · \(chat) (\(target.session.prefix(8)))"
    }

    func openPendingReview(_ target: PendingReview) {
        guard !busy, !disconnected, pendingReviews?.contains(target) == true else { return }
        let project = reviewProject(target)
        if project == root, offline == target.offline, historyConnection == target.connection {
            if target.session == sessionID {
                showEdits(review.items.first { $0.state == .pending })
            } else {
                select(target.session, showReview: true)
            }
            return
        }
        if target.connection != nil, projects[project.path]?.connection == target.connection {
            openUsingConnection(project, requested: target.session, showReview: true)
        } else if target.connection != nil {
            setupProvider(for: project, review: target)
        } else {
            openProject(project, offline: target.offline, requested: target.session, showReview: true)
        }
    }

    func refreshGit() {
        gitTask?.cancel()
        pendingReviews = nil
        guard hasProject, let root else { return }
        gitTask = Task { [weak self] in
            let status = try? await GitProject.read(root)
            guard !Task.isCancelled, let self, self.root == root else { return }
            self.repository = status
            guard let status else { return }
            let pending = try? await status.pendingReviews(server: serverURL(), sessions: sessionsDirectory())
            if !Task.isCancelled, self.root == root { pendingReviews = pending }
        }
    }

    func switchBranch(_ name: String) {
        guard !disconnected, !busy, !hasWorkRunning(in: root), review.pending == 0,
              pendingInWorktree == false, let repository else { return }
        connecting = true
        Task {
            defer { connecting = false; refreshGit() }
            do {
                try await repository.switchBranch(name) {
                    try await !repository.pendingReviews(server: serverURL(), sessions: sessionsDirectory()).isEmpty
                }
                diskRevision = UUID()
            } catch { self.error = error.localizedDescription }
        }
    }

    var newChatAccess: FileAccess {
        guard hasProject, let root else { return .readOnly }
        return projects[root.path]?.newChatAccess(in: root) ?? .readOnly
    }

    func setNewChatAccess(_ access: FileAccess, in project: URL) {
        guard hasProject, project == root, !busy, !disconnected, !localDraft else { return }
        projects[project.path, default: ProjectHistory()].rememberAccess(access, in: project)
    }

    func changeAccess(_ access: FileAccess) {
        guard hasProject, !disconnected, let sessionID, let workspace,
              !busy, !generating, !paused else { return }
        changingAccess = true
        Task {
            defer { changingAccess = false }
            do {
                try await workspace.setAccess(access, in: sessionID)
                guard self.workspace === workspace, self.sessionID == sessionID else { return }
                review.access = access
                composerRequest = UUID()
            } catch { self.error = error.localizedDescription }
        }
    }
}

extension DesktopModel {
    private var currentComposer: ComposerDraft {
        ComposerDraft(text: draft, annotations: annotations, options: options,
                      suggestActions: suggestActions, includePrevious: includePrevious)
    }

    private func archiveLocation() throws -> URL {
        DraftArchive.location(sessions: try sessionsDirectory(), defaults: historyDefaults)
    }

    @discardableResult
    func checkpointDrafts() -> Bool {
        guard !archiveUnreadable else { return false }
        var snapshot = restored
        for (key, saved) in savedDrafts {
            for (id, value) in saved.conversations where value.content.unsent {
                snapshot.conversations[key, default: [:]][id] = value.content
            }
        }
        if let root, let sessionID {
            let key = draftKey(root, connectionKey)
            for (id, value) in drafts where value.content.unsent {
                snapshot.conversations[key, default: [:]][id] = value.content
            }
            if currentComposer.unsent { snapshot.conversations[key, default: [:]][sessionID] = currentComposer }
        }
        do {
            try snapshot.write(archiveLocation())
            return true
        } catch {
            self.error = "Rexy couldn’t save drafts on this Mac. Check the available disk space."
            return false
        }
    }

    func prepareToQuit(present: @MainActor (NSAlert) -> NSApplication.ModalResponse) -> Bool {
        if sending || organizing {
            error = "Wait for the message or conversation move to finish before quitting."
            return false
        }
        saveTabs()
        let saved = checkpointDrafts()
        if !saved && hasUnsentWork {
            guard confirmDiscard(quitting: true, present: present) else { return false }
        } else if libraryEditing || editor != nil || tabs.hasUnfinishedNote || drafts.values.contains(where: { $0.tabs.hasUnfinishedNote })
                    || savedDrafts.values.contains(where: { $0.conversations.values.contains { $0.tabs.hasUnfinishedNote } }) {
            let alert = NSAlert()
            alert.messageText = "Discard unfinished notes?"
            alert.informativeText = "Attached notes and message drafts are saved on this Mac."
            alert.addButton(withTitle: "Cancel")
            alert.addButton(withTitle: "Discard and Quit")
            guard present(alert) == .alertSecondButtonReturn else { return false }
        }
        let openTabs = [tabs] + drafts.values.map(\.tabs) +
            savedDrafts.values.flatMap { $0.conversations.values.map(\.tabs) }
        if openTabs.contains(where: { $0.items.contains(where: \.hasForegroundJob) }),
           !WorkspaceTabs.confirmStop(present: present) { return false }
        for group in openTabs { group.stopTerminals() }
        if let root { historyDefaults.set(root.path, forKey: "desktop.resumeProject") }
        return true
    }

    func resumeLastConversation() {
        guard let path = historyDefaults.string(forKey: "desktop.resumeProject"),
              let url = recent.first(where: { $0.path == path }), let item = projects[path],
              let id = item.lastSession, item.visible(search: "", archive: false).contains(where: { $0.id == id }),
              FileManager.default.fileExists(atPath: path), Workspace.projectRoot(url) == url else {
            newChat()
            return
        }
        if item.localOnly == true {
            openProject(url, offline: true, requested: id, local: true)
        } else {
            openHistory(url, id: id)
        }
    }
}

extension DesktopModel {
    // A project can retain shells under more than one provider connection.
    func projectTerminals(_ url: URL) -> [WorkspaceTabs] {
        var groups = url == root ? [tabs] + drafts.values.map(\.tabs) : []
        for (key, saved) in savedDrafts where key.split(separator: ":", maxSplits: 1).last.map(String.init) == url.path {
            groups += saved.conversations.values.map(\.tabs)
        }
        return groups.filter(\.hasTerminal)
    }

    func confirmTerminalClosure(_ chats: [SidebarChat]) -> Bool {
        for chat in chats {
            let group = chat == activeChat ? tabs : drafts[chat.id]?.tabs ??
                savedDrafts[draftKey(chat.url, chat.connection)]?.conversations[chat.id]?.tabs
            if group?.items.contains(where: \.hasForegroundJob) == true {
                return WorkspaceTabs.confirmStop(present: { $0.runModal() })
            }
        }
        return true
    }

    func transferDraft(_ source: SidebarChat, to target: URL, id: String) {
        let old = draftKey(source.url, source.connection)
        let new = draftKey(target, source.connection)
        let live = source.url == root ? drafts.removeValue(forKey: source.id)
            : savedDrafts[old]?.conversations.removeValue(forKey: source.id)
        let disk = restored.conversations[old]?.removeValue(forKey: source.id)
        let oldKey = tabKey(source.id, project: source.url.path, connection: source.connection)
        let newKey = tabKey(id, project: target.path, connection: source.connection)
        if let goal = historyDefaults.string(forKey: oldKey + ".goal") {
            historyDefaults.set(goal, forKey: newKey + ".goal")
        }
        if let include = historyDefaults.object(forKey: oldKey + ".include") {
            historyDefaults.set(include, forKey: newKey + ".include")
        }
        guard let value = live?.content ?? disk else { return }
        let notes = value.annotations.map { $0.leavingProject() }
        if let live {
            live.tabs.leaveProject()
            live.tabs.save(key: newKey, root: target)
            let moved = Draft(reviewCount: 0, text: value.text, annotations: notes, tabs: live.tabs,
                              options: value.options, suggestActions: value.suggestActions, pending: nil,
                              includePrevious: value.includePrevious)
            if target == root { drafts[id] = moved }
            else {
                savedDrafts[new, default: SavedDrafts(lastSession: projects[target.path]?.lastSession,
                                                     conversations: [:])].conversations[id] = moved
            }
        } else {
            restored.conversations[new, default: [:]][id] = ComposerDraft(text: value.text, annotations: notes,
                options: value.options, suggestActions: value.suggestActions, includePrevious: value.includePrevious)
        }
    }
}

extension DesktopModel {
    func deleteConversation(_ source: SidebarChat) {
        deleteConversations([source])
    }

    func deleteConversations(_ sources: [SidebarChat]) {
        guard !busy, let source = sources.first, let item = projects[source.url.path],
              item.connectionKey == source.connection else { return }
        let ids = Set(sources.map(\.id))
        guard sources.allSatisfy({ $0.url == source.url && $0.connection == source.connection }),
              ids.isSubset(of: item.rows.map(\.id)), ids.isDisjoint(with: item.relocated ?? []) else {
            error = "The selection has changed. Select the conversations again."
            return
        }
        let current = activeChat.map(sources.contains) == true
        guard sources.allSatisfy({ monitors[$0] == nil }), !current || (!disconnected && !generating && !stopping) else {
            error = "Pause the request or reconnect before deleting a conversation."
            return
        }
        guard !archiveUnreadable, checkpointDrafts() else {
            error = "Rexy couldn’t access saved drafts. The conversation was kept."
            return
        }
        guard confirmTerminalClosure(sources) else { return }
        organizing = true
        Task {
            defer { organizing = false }
            do {
                var visits = try await deletionVisits(for: sources, in: item)
                let replacement = try await deletionReplacement(current: current, item: item, excluding: ids)
                try await StoredMessages.delete(binary: serverURL(), sessions: sessionsDirectory(),
                    connection: source.connection, visits: visits.map { ($0.url.path, $0.id) })
                if let replacement, let workspace {
                    stream?.cancel()
                    editor = nil
                    tabs.shutDown()
                    activate(replacement, on: workspace)
                }
                visits.append(contentsOf: sources.filter { item.isIncoming($0.id) })
                for visit in visits {
                    takeOver(visit)
                    forgetVisit(visit)
                }
                checkpointDrafts()
                refreshGit()
            } catch { self.error = error.localizedDescription }
        }
    }

    private func deletionReplacement(current: Bool, item: ProjectHistory, excluding ids: Set<String>) async throws -> Initial? {
        guard current else { return nil }
        guard let workspace else { throw ClientError("Reconnect before deleting the open conversation.") }
        let next = item.visible(search: "", archive: false).first {
            !ids.contains($0.id) && !item.isIncoming($0.id) && item.providerSlot(for: $0.id) == activeConnection
        }
        return try await prepare(workspace, offline: offline, session: next?.id ?? UUID().uuidString,
                                 history: item, connection: historyConnection, project: root)
    }

    private func forgetVisit(_ visit: SidebarChat) {
        let id = visit.id
        let key = draftKey(visit.url, visit.connection)
        if visit.url == root && visit.connection == connectionKey {
            drafts.removeValue(forKey: id)?.tabs.shutDown()
            sessions.removeAll { $0.id == id }
        }
        if savedDrafts[key]?.lastSession == id { savedDrafts[key]?.lastSession = nil }
        savedDrafts[key]?.conversations.removeValue(forKey: id)?.tabs.shutDown()
        restored.conversations[key]?[id] = nil
        projects[visit.url.path]?.forget(id, connection: visit.connection)
        forgetKnowledge(SidebarChat(url: visit.url, id: id, connection: visit.connection))
        let tab = tabKey(id, project: visit.url.path, connection: visit.connection)
        UserDefaults.standard.removeObject(forKey: tab)
        for suffix in [".goal", ".include", ".hidden", ".expanded"] {
            historyDefaults.removeObject(forKey: tab + suffix)
        }
        if UUID(uuidString: id) != nil {
            do {
                let copy = try archiveURL(id, connection: visit.connection)
                if FileManager.default.fileExists(atPath: copy.path) { try FileManager.default.removeItem(at: copy) }
            } catch { self.error = "Deleted the conversation, but couldn’t remove an earlier local copy." }
        }
    }
}
