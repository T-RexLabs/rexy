import AppKit
import RexyClient

extension DesktopModel {
    // The server needs a stable directory identity for its database. It receives
    // no workspace tools for this directory, even when a chat resumes.
    var chatsURL: URL? {
        guard let directory = try? sessionsDirectory() else { return nil }
        return Workspace.projectRoot(directory.deletingLastPathComponent().appendingPathComponent("Chats", isDirectory: true))
    }

    func isChats(_ url: URL) -> Bool { url.path == chatsURL?.path }
    var hasProject: Bool { root.map { !isChats($0) } ?? false }
    var projectName: String { hasProject ? root.map(projectLabel) ?? "No project" : "No project" }

    func projectLabel(_ url: URL) -> String {
        if isChats(url) { return "Chats" }
        if let name = projects[url.path]?.projectName { return name }
        let name = url.lastPathComponent
        if recent.contains(where: { $0 != url && $0.lastPathComponent == name }) {
            return name + " · " + url.deletingLastPathComponent().lastPathComponent
        }
        return name
    }

    func newChat() {
        guard let url = chatsURL, !busy else { return }
        let preferred = historyDefaults.string(forKey: "desktop.defaultConnection")
        if root == url && !disconnected && activeConnection == preferred && (!offline || localDraft) {
            startInCurrentProject()
        } else {
            openUsingConnection(url, requested: UUID().uuidString, appDefault: true)
        }
    }

    var pristine: Bool {
        !hasUnresolvedFiles && draft.isEmpty && options == ComposerOptions() && annotations.isEmpty && editor == nil && tabs.items.isEmpty &&
        previous.isEmpty && transcript.messages.isEmpty && !generating && !paused &&
        sessions.first(where: { $0.id == sessionID })?.name == "New conversation"
    }

    func startInCurrentProject() {
        if pristine {
            revealConversation()
            composerRequest = UUID()
        } else {
            select(UUID().uuidString)
        }
    }

    func pickProject(create: Bool = false, move: Bool = false, showFiles: Bool = false, source: SidebarChat? = nil) {
        guard !busy else { return }
        let url: URL
        if create {
            let panel = NSSavePanel()
            panel.title = move ? "Create Project and Move Chat" : "New Project"
            panel.nameFieldLabel = "Project name:"
            panel.prompt = move ? "Create and Move" : "Create"
            panel.canCreateDirectories = true
            guard panel.runModal() == .OK, let destination = panel.url else { return }
            do {
                try FileManager.default.createDirectory(at: destination, withIntermediateDirectories: false)
                url = destination
            } catch {
                self.error = "Could not create the project. " + error.localizedDescription
                return
            }
        } else {
            let panel = NSOpenPanel()
            panel.canChooseFiles = false
            panel.canChooseDirectories = true
            panel.canCreateDirectories = true
            panel.prompt = move ? "Move Chat" : "Open Project"
            if move { panel.message = "Move this chat to the selected folder. Rexy will use it for project files." }
            guard panel.runModal() == .OK, let destination = panel.url else { return }
            url = destination
        }
        if let source { moveBackground(source, to: url) }
        else { useProject(url, movingChat: move, showFiles: showFiles) }
    }

    /// Opening a project from File or the sidebar leaves an unrelated chat in place.
    func useProject(_ url: URL, movingChat: Bool, showFiles: Bool = false) {
        let target = Workspace.projectRoot(url)
        if movingChat {
            moveConversation(to: target, showFiles: showFiles)
        } else {
            openUsingConnection(target)
        }
    }

    func moveToChats() {
        if let chatsURL { moveConversation(to: chatsURL) }
    }

    func openOriginalReview(_ chat: EarlierChat) {
        let target = URL(fileURLWithPath: chat.path, isDirectory: true)
        let setup = activeProfile.map { Setup(profile: $0, selected: "", models: providerModels) }
        openProject(target, offline: offline, setup: setup, requested: chat.id, showReview: true)
    }

    func moveConversation(to folder: URL, showFiles: Bool = false) {
        let target = Workspace.projectRoot(folder)
        guard !busy, target != root, sessionID != nil else { return }
        if let activeChat, !confirmTerminalClosure([activeChat]) { return }
        // Keep the connection of this conversation even if the destination
        // normally uses another account. Never replay a chat to its default.
        let setup = activeProfile.map {
            Setup(profile: $0, selected: catalog?.choices.current ?? "", models: providerModels)
        }
        openProject(target, offline: offline, setup: setup, requested: UUID().uuidString,
                    moving: true, local: localDraft, showFiles: showFiles)
    }

    func openUsingConnection(_ folder: URL, requested: String? = nil, showReview: Bool = false, appDefault: Bool = false) {
        guard !busy else { return }
        let url = Workspace.projectRoot(folder)
        let history = appDefault ? nil : projects[url.path]
        if history?.localOnly == true, let requested, history?.rows.contains(where: { $0.id == requested }) == true {
            openProject(folder, offline: true, requested: requested, local: true)
            return
        }
        if history?.provider == "configured" {
            openProject(folder, offline: false, requested: requested, showReview: showReview)
            return
        }
        if history?.provider == "offline" && history?.localOnly != true {
            openProject(folder, offline: true, requested: requested, showReview: showReview)
            return
        }
        let slot = history?.connection ?? historyDefaults.string(forKey: "desktop.defaultConnection")
        guard let slot else {
            if let history, history.provider != nil, history.localOnly != true {
                setupProvider(for: folder)
                historyTarget = requested
                return
            }
            openProject(folder, offline: true, requested: requested, showReview: showReview, local: true)
            return
        }
        if slot == activeConnection, let activeProfile, !disconnected, providerFailure == nil {
            let setup = Setup(profile: activeProfile, selected: "", models: providerModels)
            openProject(folder, offline: false, setup: setup, requested: requested, showReview: showReview)
            return
        }
        connecting = true
        Task {
            do {
                let setup = try await restoredConnection(slot)
                connecting = false
                openProject(folder, offline: false, setup: setup, requested: requested, showReview: showReview)
            } catch {
                connecting = false
                if appDefault && root == nil {
                    openProject(folder, offline: true, requested: requested, local: true)
                } else {
                    setupProvider(for: url, recovery: (slot, error.localizedDescription))
                    historyTarget = requested
                }
            }
        }
    }

    /// A draft created before setup can outlive setup in a different folder.
    /// Use the same transfer as first connection. Never send or replay history.
    func connectUnassignedDraft(in url: URL, id: String) {
        guard localDraft, !busy, root == url, sessionID == id, previous.isEmpty,
              let session = sessions.first(where: { $0.id == id }),
              session.activityMs == nil, session.preview == nil,
              let slot = historyDefaults.string(forKey: "desktop.defaultConnection") else { return }
        connecting = true
        Task {
            let setup = try? await restoredConnection(slot)
            connecting = false
            guard let setup, localDraft, root == url, sessionID == id, previous.isEmpty,
                  transcript.messages.isEmpty, !disconnected,
                  historyDefaults.string(forKey: "desktop.defaultConnection") == slot else { return }
            openProject(url, offline: false, setup: setup, requested: UUID().uuidString, moving: true)
        }
    }

    private func restoredConnection(_ slot: String) async throws -> Setup {
        let parts = slot.split(separator: "-", maxSplits: 1)
        guard let raw = parts.first, let provider = Provider(rawValue: String(raw)) else {
            throw ClientError("Choose a provider for this conversation.")
        }
        let name = parts.count == 2 ? String(parts[1]) : ""
        guard try ProviderProfile.connectionName(provider, name: name) == slot else {
            throw ClientError("Check the saved connection name.")
        }
        let key = provider == .chatgpt ? "" : try await Task.detached { try ProviderKeys.read(slot, interactive: false) }.value
        let config = try Self.support().appendingPathComponent("Providers/" + slot)
        let profile = try ProviderProfile(provider: provider, config: config, apiKey: key, name: name)
        if provider == .chatgpt {
            guard let account = try await profile.account(binary: serverURL()),
                  account == historyDefaults.string(forKey: "desktop.account." + slot) else {
                throw ClientError("Confirm the ChatGPT account before reopening this chat.")
            }
        }
        let models = try await profile.models(binary: serverURL())
        return Setup(profile: profile, selected: "", models: models)
    }
}

extension DesktopModel {
    var previewURL: URL? {
        guard hasProject, let root, let origin = projects[root.path]?.previewOrigin,
              let url = URL(string: origin), RecentSites.origin(url) == origin else { return nil }
        return url
    }
}
