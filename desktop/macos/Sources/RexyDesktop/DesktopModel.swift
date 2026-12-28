import AppKit
import RexyClient
import SwiftUI

@MainActor
final class DesktopModel: ObservableObject {
    @Published private(set) var root: URL?
    @Published private(set) var sessions: [Session] = []
    @Published private(set) var sessionID: String?
    @Published private(set) var transcript = Transcript()
    @Published private(set) var connecting = false
    @Published private(set) var sending = false
    @Published private(set) var offline = true
    @Published var error: String?
    @Published var draft = ""
    @Published var annotations: [Annotation] = []
    @Published var editor: Annotation?
    @Published var review = ReviewModel()
    @Published var proposing = false
    @Published var tabs = WorkspaceTabs()
    @Published var layout = LayoutMode.split
    @Published var searchRequest = UUID()
    @Published var composerRequest = UUID()
    @Published var recent: [URL] = []

    private var workspace: Workspace?
    private var stream: Task<Void, Never>?
    private struct Draft {
        let text: String
        let annotations: [Annotation]
        let tabs: WorkspaceTabs
        let pending: Prompt?
    }

    private var drafts: [String: Draft] = [:]
    private var pending: Prompt?

    var title: String {
        sessions.first { $0.id == sessionID }?.name ?? "New conversation"
    }

    var message: String {
        Annotation.message(draft, with: annotations)
    }

    var canSend: Bool {
        let input = message.trimmingCharacters(in: .whitespacesAndNewlines)
        return !input.isEmpty && input.utf8.count <= 4096
    }

    private func confirmDiscard() -> Bool {
        let otherDrafts = drafts.values.contains { !$0.text.isEmpty || !$0.annotations.isEmpty }
        guard !draft.isEmpty || !annotations.isEmpty || otherDrafts else { return true }
        let alert = NSAlert()
        alert.messageText = "Discard unsent drafts and annotations?"
        alert.informativeText = "Opening another project closes all tabs and clears unsent notes across conversations."
        alert.addButton(withTitle: "Cancel")
        alert.addButton(withTitle: "Discard and Open")
        return alert.runModal() == .alertSecondButtonReturn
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

    func chooseProject(offline: Bool) {
        guard !connecting, !sending, !review.deciding else { return }
        let picker = NSOpenPanel()
        picker.canChooseFiles = false
        picker.canChooseDirectories = true
        picker.prompt = offline ? "Open Offline" : "Open with Provider"
        picker.message = offline
            ? "Offline uses the local test provider and separate desktop history."
            : "Rexy will use your configured provider. Messages and project context may leave your Mac."
        guard picker.runModal() == .OK, let url = picker.url else { return }

        openProject(url, offline: offline)
    }

    func openProject(_ url: URL, offline: Bool) {
        guard !sending, !connecting, !review.deciding else { return }
        if url == root, self.offline == offline, sessionID != nil { return }
        guard confirmDiscard() else { return }
        tabs.appWindow.stop()
        connecting = true
        stream?.cancel()
        Task {
            await workspace?.close()
            workspace = nil
            reset()
            self.offline = offline
            do {
                let state = try FileManager.default.url(
                    for: .applicationSupportDirectory, in: .userDomainMask,
                    appropriateFor: nil, create: true
                ).appendingPathComponent("RexyDesktop/Sessions", isDirectory: true)
                let server = try await Workspace.connect(
                    binary: serverURL(), root: url, state: state, offline: offline
                )
                await resume(server, root: url)
            } catch {
                self.error = error.localizedDescription
            }
            connecting = false
        }
    }

    func resume(_ server: Workspace, root url: URL) async {
        workspace = server
        root = url
        recent.removeAll { $0 == url }
        recent.insert(url, at: 0)
        do {
            sessions = try await server.sessions()
            await activate(sessions.first?.id ?? UUID().uuidString, on: server)
        } catch {
            self.error = error.localizedDescription
        }
    }

    private func serverURL() throws -> URL {
        let bundled = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/rexy-server")
        if FileManager.default.isExecutableFile(atPath: bundled.path) {
            return bundled
        }
        if let path = ProcessInfo.processInfo.environment["REXY_DESKTOP_SERVER"], path.hasPrefix("/") {
            return URL(fileURLWithPath: path)
        }
        throw ClientError("Build the app bundle or set REXY_DESKTOP_SERVER to the matching executable.")
    }

    private func reset() {
        root = nil
        sessions = []
        sessionID = nil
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
        guard let workspace, !connecting, !sending, !review.deciding else { return }
        guard id != sessionID else { return }
        stream?.cancel()
        tabs.cancelLookup()
        tabs.appWindow.stop()
        editor = nil
        if let sessionID {
            drafts[sessionID] = Draft(text: draft, annotations: annotations, tabs: tabs, pending: pending)
        }
        connecting = true
        Task {
            await activate(id, on: workspace)
            connecting = false
        }
    }

    private func activate(_ id: String, on server: Workspace) async {
        error = nil
        sessionID = nil
        transcript = Transcript()
        review = ReviewModel()
        proposing = false
        let saved = drafts.removeValue(forKey: id)
        pending = saved?.pending
        draft = saved?.text ?? ""
        annotations = saved?.annotations ?? []
        tabs.appWindow.stop()
        tabs = saved?.tabs ?? WorkspaceTabs()
        do {
            try await server.open(id)
            sessions = try await server.sessions()
            sessionID = id
            stream = Task { [weak self] in
                while !Task.isCancelled {
                    do {
                        guard let cursor = self?.transcript.cursor else { return }
                        let page = try await server.events(id, after: cursor)
                        try Task.checkCancellation()
                        guard page.mode == "plan" || page.mode == "review" else {
                            throw ClientError("This conversation is outside Plan or Review mode.")
                        }
                        if self?.transcript.cursor != page.through || self?.transcript.draft != page.draft {
                            self?.transcript.receive(page)
                        }
                        if let self {
                            self.review.receive(page, messages: self.transcript.messages, session: id, on: server)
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
        } catch {
            self.error = error.localizedDescription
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
    }

    func send(proposal: Prompt? = nil) {
        guard let workspace, let sessionID, !sending, !connecting, !review.deciding else { return }
        let prompt: Prompt
        do {
            let input = try proposal ?? Prompt(message)
            if let pending, pending.text == input.text {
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
