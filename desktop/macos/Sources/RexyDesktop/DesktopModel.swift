import AppKit
import RexyClient
import SwiftUI

@MainActor
final class DesktopModel: ObservableObject {
    @Published private(set) var root: URL?
    @Published var sessions: [Session] = [] { didSet { recordHistory() } }
    @Published private(set) var sessionID: String?
    @Published private(set) var transcript = Transcript()
    @Published private(set) var connecting = false
    @Published private(set) var sending = false
    @Published private(set) var offline = true
    @Published private(set) var provider: Provider?
    @Published private(set) var catalog: ModelCatalog?
    @Published private(set) var changingModel = false
    @Published private(set) var refreshing = false
    @Published var showingProviders = false
    var providerTarget: URL?
    #if REXY_SCREENSHOTS
    var sampleProvider: Provider = .chatgpt
    #endif
    var preferredProvider: Provider {
        #if REXY_SCREENSHOTS
        return sampleProvider
        #else
        let saved = providerTarget.flatMap { projects[$0.path]?.provider }
        return Provider(rawValue: saved ?? UserDefaults.standard.string(forKey: "lastProvider") ?? "") ?? .chatgpt
        #endif
    }
    var activeConnection: String? { activeProfile?.connection }
    struct Setup {
        let profile: ProviderProfile
        let selected: String
        let models: [ProviderModel]
    }

    var pendingProfile: Setup?
    private var providerModels: [ProviderModel] = []

    var modelOptions: [ModelCatalog.Entry] {
        guard let catalog else { return [] }
        if provider != nil { return catalog.entries(for: providerModels) }
        return catalog.choices.models.filter { !$0.id.isEmpty }
    }
    @Published var error: String?
    @Published var draft = ""
    @Published private(set) var paused = false
    @Published private(set) var generating = false
    @Published var sourceQuery: SourceQuery?
    @Published var suggestActions = false
    @Published private(set) var repository: GitProject?
    @Published private(set) var inputTokens: Int?
    @Published private(set) var tokenLimit: Int?
    @Published var diskRevision = UUID()
    private var gitTask: Task<Void, Never>?
    @Published var focusLines: ClosedRange<Int>?
    @Published var lineRequest = UUID()
    @Published var annotations: [Annotation] = []
    @Published var editor: Annotation?
    @Published var review = ReviewModel()
    @Published var proposing = false
    @Published var tabs = WorkspaceTabs()
    @Published var layout = LayoutMode.split
    @Published var searchRequest = UUID()
    @Published var composerRequest = UUID()
    @Published var recent: [URL] = []

    @Published var projects: [String: ProjectHistory] = [:] {
        didSet {
            if let data = try? JSONEncoder().encode(projects) { UserDefaults.standard.set(data, forKey: Self.historyKey) }
        }
    }
    var historyTarget: String?
    init() {
        if let data = UserDefaults.standard.data(forKey: Self.historyKey),
           let stored = try? JSONDecoder().decode([String: ProjectHistory].self, from: data) {
            projects = stored
            recent = stored.keys.sorted().map { URL(fileURLWithPath: $0, isDirectory: true) }
        }
    }

    var workspace: Workspace?
    private var activeProfile: ProviderProfile?
    private var stream: Task<Void, Never>?
    private struct Draft {
        let text: String
        let annotations: [Annotation]
        let tabs: WorkspaceTabs
        let suggestActions: Bool
        let pending: Prompt?
    }

    private var drafts: [String: Draft] = [:]
    private var pending: Prompt?

    var title: String {
        root.flatMap { projects[$0.path]?.rows.first { $0.id == sessionID }?.name } ?? "New conversation"
    }

    var message: String {
        let text = Annotation.message(draft, with: annotations)
        guard suggestActions, !offline, !text.isEmpty else { return text }
        return text + "\n" + DesktopAction.instructions
    }

    private func confirmDiscard() -> Bool {
        let otherDrafts = drafts.values.contains { !$0.text.isEmpty || !$0.annotations.isEmpty }
        guard !draft.isEmpty || !annotations.isEmpty || otherDrafts else { return true }
        let alert = NSAlert()
        alert.messageText = "Discard unsent drafts and annotations?"
        alert.informativeText = "Switching projects or providers closes all tabs and clears unsent notes across conversations."
        alert.addButton(withTitle: "Cancel")
        alert.addButton(withTitle: "Discard and Open")
        return alert.runModal() == .alertSecondButtonReturn
    }

    func follow(_ url: URL) {
        if BrowserModel.allowed(url) {
            revealWorkspace()
            tabs.newBrowser(url)
            return
        }
        guard let root else { return }
        let path = url.scheme == "rexy-file" ? String(url.path.dropFirst()) : url.relativeString
        guard let file = WorkspaceReference.file(path, root: root) else {
            error = "This link is outside the project or the file is unavailable."
            return
        }
        revealWorkspace()
        tabs.show(.files(file))
    }

    func newBrowser() {
        revealWorkspace()
        tabs.newBrowser()
    }

    func revealWorkspace() {
        if layout == .chat { layout = .split }
    }

    func attach(_ annotation: Annotation) {
        guard sessionID != nil, !connecting, !sending else { return }
        if let index = annotations.firstIndex(where: { $0.id == annotation.id }) {
            annotations[index] = annotation
        } else {
            annotations.append(annotation)
        }
        if layout == .workspace { layout = .split }
        composerRequest = UUID()
    }

    func remove(_ annotation: Annotation) {
        guard !sending else { return }
        annotations.removeAll { $0.id == annotation.id }
    }

    func chooseFile() {
        let panel = NSOpenPanel()
        panel.directoryURL = root
        if panel.runModal() == .OK, let url = panel.url {
            revealWorkspace()
            tabs.show(.files(url))
        }
    }

    static func support() throws -> URL {
        try FileManager.default.url(for: .applicationSupportDirectory, in: .userDomainMask,
                                    appropriateFor: nil, create: true)
            .appendingPathComponent("RexyDesktop", isDirectory: true)
    }

    var busy: Bool { connecting || sending || changingModel || review.deciding }

    func setupProvider(for target: URL?) {
        guard !busy, !showingProviders else { return }
        historyTarget = nil
        providerTarget = target
        showingProviders = true
    }

    func finishSetup() {
        defer { pendingProfile = nil; providerTarget = nil; historyTarget = nil }
        guard let setup = pendingProfile else { return }
        if let providerTarget {
            let requested = projects[providerTarget.path]?.connection == setup.profile.connection ? historyTarget : nil
            openProject(providerTarget, offline: false, setup: setup, requested: requested)
        } else {
            chooseProject(offline: false, setup: setup)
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

    func openProject(_ url: URL, offline: Bool, setup: Setup? = nil, requested: String? = nil) {
        guard !busy else { return }
        let reconnect = url.standardizedFileURL == root?.standardizedFileURL &&
            self.offline == offline && activeConnection == setup?.profile.connection
        if reconnect && setup == nil && sessionID != nil { return }
        guard confirmDiscard() else { return }
        tabs.cancelLookup()
        tabs.appWindow.stop()
        connecting = true
        Task {
            defer { connecting = false }
            var candidate: Workspace?
            do {
                let binary = try serverURL()
                var state = try Self.support().appendingPathComponent("Sessions", isDirectory: true)
                if let setup { state.appendPathComponent(setup.profile.connection, isDirectory: true) }
                // Two servers cannot own the same project database. Release that lock only
                // for a reconnect, and restore the old session if the replacement fails.
                if reconnect {
                    stream?.cancel()
                    await workspace?.close()
                    workspace = nil
                }
                let initial: Initial
                let server: Workspace
                do {
                    server = try await Workspace.connect(
                        binary: binary, root: url, state: state, offline: offline, profile: setup?.profile
                    )
                    candidate = server
                    initial = try await prepare(server, offline: offline, selected: requested == nil ? setup?.selected : nil, session: requested)
                } catch {
                    await candidate?.close()
                    candidate = nil
                    if reconnect, let sessionID {
                        let restored = try await Workspace.connect(
                            binary: binary, root: url, state: state, offline: offline, profile: activeProfile
                        )
                        candidate = restored
                        let original = try await prepare(restored, offline: offline, session: sessionID)
                        drafts[sessionID] = Draft(text: draft, annotations: annotations, tabs: tabs, suggestActions: suggestActions, pending: pending)
                        install(restored, root: url, initial: original)
                        candidate = nil
                    }
                    throw error
                }
                let previous = workspace
                stream?.cancel()
                reset()
                self.offline = offline
                activeProfile = setup?.profile
                provider = setup?.profile.provider
                providerModels = setup?.models ?? []
                install(server, root: url, initial: initial)
                await previous?.close()
            } catch {
                await candidate?.close()
                if workspace == nil { sessionID = nil }
                self.error = error.localizedDescription
            }
        }
    }

    private struct Initial {
        let session: String
        let sessions: [Session]
        let catalog: ModelCatalog?
    }

    private func prepare(_ server: Workspace, offline: Bool, selected: String? = nil,
                         session: String? = nil) async throws -> Initial {
        var id: String
        if let session { id = session }
        else { id = try await server.sessions().first?.id ?? UUID().uuidString }
        try await server.open(id)
        var snapshot = offline ? nil : try await server.catalog(id)
        // Keep a resumed conversation's model intact. A different setup choice starts a fresh chat.
        if let selected, snapshot?.choices.current != selected {
            id = UUID().uuidString
            try await server.open(id)
            snapshot = try await server.catalog(id)
            guard snapshot?.choices.current == selected else {
                throw ClientError("Rexy couldn’t confirm the requested model. Reconnect the provider.")
            }
        }
        return Initial(session: id, sessions: try await server.sessions(), catalog: snapshot)
    }

    private func install(_ server: Workspace, root url: URL, initial: Initial) {
        workspace = server
        root = url
        repository = nil
        refreshGit()
        recent.removeAll { $0.path == url.path }
        recent.insert(url, at: 0)
        activate(initial, on: server)
    }

    func resume(_ server: Workspace, root url: URL) async {
        do {
            let initial = try await prepare(server, offline: offline)
            install(server, root: url, initial: initial)
        } catch { self.error = error.localizedDescription }
    }

    func refreshModels() {
        guard let workspace, let sessionID, !offline, !busy, !refreshing else { return }
        refreshing = true
        Task {
            defer { refreshing = false }
            do {
                if let profile = activeProfile {
                    let list = try await profile.models(binary: serverURL())
                    guard self.workspace === workspace, self.sessionID == sessionID else { return }
                    providerModels = list
                    catalog = try await workspace.catalog(sessionID)
                    return
                }
                for step in 0..<90 {
                    let result = try await workspace.catalog(sessionID, refresh: step == 0 ? true : nil)
                    guard self.workspace === workspace, self.sessionID == sessionID else { return }
                    catalog = result
                    if !result.pending { return }
                    try await Task.sleep(for: .milliseconds(500))
                }
                throw ClientError("Model lookup timed out. Try refreshing again.")
            } catch {
                if self.workspace === workspace && self.sessionID == sessionID { self.error = error.localizedDescription }
            }
        }
    }

    func chooseModel(_ entry: ModelCatalog.Entry, effort: String? = nil) {
        guard let workspace, let sessionID, !offline, !busy, !refreshing, modelOptions.contains(entry) else { return }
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

    func serverURL() throws -> URL {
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

    private func tabKey(_ id: String) -> String {
        "desktop.tabs." + (root?.path ?? "") + "." + (activeConnection ?? (offline ? "offline" : "configured")) + "." + id
    }

    func saveTabs() {
        guard let root, let sessionID else { return }
        tabs.save(key: tabKey(sessionID), root: root)
    }

    private func reset() {
        saveTabs()
        root = nil
        sessions = []
        sessionID = nil
        generating = false
        paused = false
        transcript = Transcript()
        review = ReviewModel()
        proposing = false
        draft = ""
        editor = nil
        annotations = []
        tabs.shutDown()
        for saved in drafts.values { saved.tabs.shutDown() }
        tabs = WorkspaceTabs()
        pending = nil
        error = nil
        drafts = [:]
    }

    func select(_ id: String) {
        guard let workspace, !busy, id != sessionID else { return }
        tabs.cancelLookup()
        tabs.appWindow.stop()
        connecting = true
        Task {
            defer { connecting = false }
            do {
                let initial = try await prepare(workspace, offline: offline, session: id)
                stream?.cancel()
                editor = nil
                saveTabs()
                if let sessionID {
                    drafts[sessionID] = Draft(text: draft, annotations: annotations, tabs: tabs, suggestActions: suggestActions, pending: pending)
                }
                activate(initial, on: workspace)
            } catch { self.error = error.localizedDescription }
        }
    }

    private func activate(_ initial: Initial, on server: Workspace) {
        let id = initial.session
        sessions = initial.sessions
        catalog = initial.catalog
        error = nil
        sessionID = nil
        generating = false
        paused = false
        transcript = Transcript()
        review = ReviewModel()
        proposing = false
        let saved = drafts.removeValue(forKey: id)
        suggestActions = saved?.suggestActions ?? false
        pending = saved?.pending
        draft = saved?.text ?? ""
        annotations = saved?.annotations ?? []
        tabs.appWindow.stop()
        tabs = saved?.tabs ?? WorkspaceTabs()
        if saved == nil, let root { tabs.restore(key: tabKey(id), root: root) }
        sessionID = id
        inputTokens = nil
        tokenLimit = nil
        recordHistory()
        stream = Task { [weak self] in
            while !Task.isCancelled {
                do {
                    guard let cursor = self?.transcript.cursor else { return }
                    let page = try await server.events(id, after: cursor)
                    try Task.checkCancellation()
                    guard page.mode == "plan" || page.mode == "review" else {
                        throw ClientError("This conversation is outside Plan or Review mode.")
                    }
                    if self?.tokenLimit != page.contextWindowTokens { self?.tokenLimit = page.contextWindowTokens }
                    if self?.paused != (page.paused == true) { self?.paused = page.paused == true }
                    let running = page.paused != true && (page.draft != nil || page.activity?.work != nil || (page.conversation?.waiting ?? 0) > 0)
                    if self?.generating != running { self?.generating = running }
                    if self?.transcript.cursor != page.through || self?.transcript.draft != page.draft {
                        self?.transcript.receive(page)
                    }
                    if let self {
                        self.review.receive(page, messages: self.transcript.messages, session: id, on: server)
                    }
                    if page.events.contains(where: { $0.kind == "ended" || $0.kind == "assistant" }) {
                        let refreshed = try? await server.sessions()
                        if !Task.isCancelled, let refreshed { self?.sessions = refreshed }
                        if self?.offline == false {
                            let usage = try? await server.contextUsage(id)
                            if !Task.isCancelled { self?.inputTokens = usage }
                        }
                    }
                    if !page.more {
                        try await Task.sleep(for: .milliseconds(500))
                    }
                } catch {
                    guard !Task.isCancelled else { return }
                    self?.error = error.localizedDescription
                    self?.sessionID = nil
                    return
                }
            }
        }
    }

    func showNotes() {
        revealWorkspace()
        review.section = .notes
        tabs.patch = nil
        tabs.show(.changes)
    }

    func showEdits(_ edit: EditSummary? = nil) {
        guard let sessionID, let workspace else { return }
        revealWorkspace()
        tabs.patch = nil
        tabs.show(.changes)
        review.section = .edits
        if let edit { review.select(edit, session: sessionID, on: workspace) }
    }

    func linkEdits(_ message: Event) async {
        guard let sessionID, let workspace else { return }
        await review.link(message, session: sessionID, on: workspace)
    }

    func decide(_ snapshot: ReviewedEdit, approve: Bool) async {
        guard let workspace, snapshot.session == sessionID, !connecting, !sending else { return }
        await review.decide(snapshot, approve: approve, on: workspace)
        if approve { diskRevision = UUID(); refreshGit() }
    }

    func resumeGeneration() {
        guard let workspace, let sessionID, paused, !busy else { return }
        sending = true
        Task {
            defer { sending = false }
            do {
                if try await workspace.resume(sessionID) { paused = false }
            } catch { self.error = error.localizedDescription }
        }
    }

    func stopGeneration() {
        guard let workspace, let sessionID else { return }
        Task {
            do {
                _ = try await workspace.interrupt(sessionID)
                if self.sessionID == sessionID { generating = false }
            } catch { self.error = error.localizedDescription }
        }
    }

    func send(proposal: Prompt? = nil) {
        guard let workspace, let sessionID, !busy else { return }
        guard offline || catalog != nil else {
            error = "Refresh models or reconnect before sending."
            return
        }
        let prompt: Prompt
        do {
            let images = annotations.compactMap(\.image)
            let input = try Prompt(proposal?.text ?? message, images: images)
            if let pending, pending.text == input.text, pending.images == images {
                prompt = pending
            } else {
                prompt = input
            }
        } catch {
            self.error = error.localizedDescription
            return
        }

        pending = prompt
        sending = true
        error = nil
        Task {
            defer { sending = false }
            do {
                try await workspace.send(prompt, to: sessionID, propose: proposal != nil)
                if proposal != nil {
                    review.requested(prompt.id)
                    showEdits()
                }
                pending = nil
                draft = ""
                annotations = []
                for item in tabs.items {
                    if case .browser(let browser) = item.content, browser.picking {
                        browser.picking = false
                    }
                }
                sessions = try await workspace.sessions()
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}

extension DesktopModel {
    func refreshGit() {
        gitTask?.cancel()
        guard let root else { return }
        gitTask = Task { [weak self] in
            let status = try? await GitProject.read(root)
            if !Task.isCancelled, self?.root == root { self?.repository = status }
        }
    }

    func switchBranch(_ name: String) {
        guard !busy, !generating, review.pending == 0, let repository else { return }
        connecting = true
        Task {
            defer { connecting = false; refreshGit() }
            do {
                try await repository.switchBranch(name)
                diskRevision = UUID()
            } catch { self.error = error.localizedDescription }
        }
    }

    func enterReview() {
        guard let sessionID, let workspace, !busy, !generating else { return }
        connecting = true
        Task {
            defer { connecting = false }
            do { try await workspace.enterReview(sessionID) }
            catch { self.error = error.localizedDescription }
        }
    }
}
