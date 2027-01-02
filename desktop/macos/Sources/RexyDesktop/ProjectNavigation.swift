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
        let preferred = historyDefaults.string(forKey: "desktop.defaultConnection")
        if pristine && (historyConnection == nil || preferred == nil || activeConnection == preferred) {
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
        if projects[target.path]?.connection == historyConnection, historyConnection != nil {
            openUsingConnection(target, requested: chat.id, showReview: true)
        } else {
            let setup = activeProfile.map { Setup(profile: $0, selected: "", models: providerModels) }
            openProject(target, offline: offline, setup: setup, requested: chat.id, showReview: true)
        }
    }

    func moveConversation(to folder: URL, showFiles: Bool = false) {
        let target = Workspace.projectRoot(folder)
        guard !busy, !disconnected, target != root, sessionID != nil else { return }
        if let activeChat, !confirmTerminalClosure([activeChat]) { return }
        // Keep the connection of this conversation even if the destination
        // normally uses another account. Never replay a chat to its default.
        let setup = activeProfile.map {
            Setup(profile: $0, selected: catalog?.choices.current ?? "", models: providerModels)
        }
        openProject(target, offline: offline, setup: setup, requested: UUID().uuidString,
                    moving: true, local: localDraft, showFiles: showFiles)
    }

    func desiredSlot(in history: ProjectHistory, for id: String?) -> String? {
        let fallback = historyDefaults.string(forKey: "desktop.defaultConnection")
        if let id, history.rows.contains(where: { $0.id == id }) {
            return history.providerSlot(for: id) ?? fallback
        }
        return fallback ?? history.connection
    }

    func openUsingConnection(_ folder: URL, requested: String? = nil, showReview: Bool = false,
                             appDefault: Bool = false, library: LibrarySwitch? = nil, removing: URL? = nil) {
        guard !busy else { return }
        let url = Workspace.projectRoot(folder)
        let history = appDefault ? nil : projects[url.path]
        if history?.localOnly == true, let requested, history?.rows.contains(where: { $0.id == requested }) == true {
            openProject(folder, offline: true, requested: requested, local: true, removing: removing)
            return
        }
        if history?.provider == "configured" {
            openProject(folder, offline: false, requested: requested, showReview: showReview, removing: removing)
            return
        }
        if history?.provider == "offline" && history?.localOnly != true {
            openProject(folder, offline: true, requested: requested, showReview: showReview, removing: removing)
            return
        }
        let indexed = history ?? ProjectHistory()
        let resume = indexed.visible(search: "", archive: false)
        let id = requested ?? resume.first(where: { $0.id == indexed.lastSession })?.id ?? resume.first?.id
        let slot = desiredSlot(in: indexed, for: id) ?? projects[url.path]?.connection
        guard let slot else {
            if let history, history.provider != nil, history.localOnly != true {
                setupProvider(for: folder)
                historyTarget = requested
                return
            }
            openProject(folder, offline: true, requested: requested, showReview: showReview, local: true, removing: removing)
            return
        }
        if slot == activeConnection, let activeProfile, !disconnected {
            let setup = Setup(profile: activeProfile, selected: "", models: providerModels)
            openProject(folder, offline: false, setup: setup, requested: id, showReview: showReview, library: library, removing: removing)
            return
        }
        connecting = true
        Task {
            do {
                let setup = try await restoredConnection(slot)
                connecting = false
                openProject(folder, offline: false, setup: setup, requested: id, showReview: showReview, library: library, removing: removing)
            } catch {
                if let id, let storage = indexed.connection,
                   indexed.rows.contains(where: { $0.id == id }), !indexed.isIncoming(id) {
                    await showLocalHistory(url, storage: storage, id: id, slot: slot, reason: error.localizedDescription)
                    connecting = false
                    return
                }
                connecting = false
                if appDefault && root == nil && projects[url.path]?.connection == nil {
                    openProject(folder, offline: true, requested: requested, local: true, removing: removing)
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

    var savedProviderSlots: [String] {
        Provider.allCases.flatMap { provider in
            let names = historyDefaults.stringArray(forKey: "connections." + provider.rawValue) ?? []
            return ([""] + names).compactMap { name -> String? in
                guard let slot = try? ProviderProfile.connectionName(provider, name: name),
                      historyDefaults.string(forKey: "desktop.model." + slot) != nil,
                      provider != .chatgpt || historyDefaults.string(forKey: "desktop.account." + slot) != nil
                else { return nil }
                return slot
            }
        }
    }

    func switchProvider(to slot: String) {
        guard canSwitchProvider, let root, let sessionID, historyConnection != nil, slot != activeConnection,
              savedProviderSlots.contains(slot) else { return }
        connecting = true
        Task {
            do {
                let setup = try await restoredConnection(slot)
                guard let model = historyDefaults.string(forKey: "desktop.model." + slot),
                      setup.models.contains(where: { $0.id == model }) else {
                    throw ClientError("Choose an available model for this connection.")
                }
                connecting = false
                openProject(root, offline: false,
                            setup: Setup(profile: setup.profile, selected: model, models: setup.models), requested: sessionID)
            } catch {
                connecting = false
                setupProvider(for: root, recovery: (slot, error.localizedDescription))
            }
        }
    }

    private func restoredConnection(_ slot: String) async throws -> Setup {
        let (provider, name) = try ProviderProfile.parseSlot(slot)
        if provider != .chatgpt, historyDefaults.string(forKey: "desktop.model." + slot) == nil {
            throw ClientError("No API key is saved for this connection. Load or enter a key to reconnect.")
        }
        let key = provider == .chatgpt ? "" : try await ProviderKeys.read(slot, interactive: false, defaults: historyDefaults).value
        let config = try Self.support().appendingPathComponent("Providers/" + slot)
        let profile = try ProviderProfile(provider: provider, config: config, apiKey: key, name: name)
        if provider == .chatgpt {
            let expected = historyDefaults.string(forKey: "desktop.account." + slot)
            guard expected != "Default account" else {
                throw ClientError("Confirm the ChatGPT account. The saved sign-in has no account identifier.")
            }
            try DesktopAccount.requireSame(try await profile.account(binary: serverURL()), as: expected)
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
