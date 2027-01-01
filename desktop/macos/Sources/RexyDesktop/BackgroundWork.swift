import Foundation
import RexyClient

enum ChatWork: String {
    case running = "Working"
    case paused = "Paused"
    case review = "Review"
    case failed = "Needs attention"
    case disconnected = "Disconnected"
    case finished = "Done"

    static func status(_ page: EventPage, failure: Bool) -> Self {
        if page.paused == true { return .paused }
        if failure && page.activity?.work == nil { return .failed }
        if page.more || page.progress != nil { return .running }
        if page.edits?.contains(where: { $0.state == .pending }) == true { return .review }
        return .finished
    }
}

extension DesktopModel {
    var activeChat: SidebarChat? {
        guard let root, let sessionID else { return nil }
        return SidebarChat(url: root, id: sessionID, connection: connectionKey)
    }

    func receiveReplies(_ events: [Event], in chat: SidebarChat) {
        // A second reply in an unread chat need not change its sidebar row.
        if events.contains(where: { $0.kind == "user" || $0.kind == "assistant" }) {
            conversationSearch.linkRevision = UUID()
        }
        guard readingChat != chat, events.contains(where: { $0.kind == "assistant" && $0.text?.isEmpty == false }),
              projects[chat.url.path]?.isUnread(chat.id, connection: chat.connection) == false else { return }
        projects[chat.url.path]?.setUnread(true, for: chat.id, connection: chat.connection)
    }

    func readReplies(in chat: SidebarChat?) {
        readingChat = chat
        guard let chat, projects[chat.url.path]?.isUnread(chat.id, connection: chat.connection) == true else { return }
        projects[chat.url.path]?.setUnread(false, for: chat.id, connection: chat.connection)
    }

    func status(_ chat: SidebarChat) -> ChatWork? {
        guard chat == activeChat else { return work[chat] }
        if disconnected { return .disconnected }
        if paused || tabs.appWindow.control?.paused == true { return .paused }
        if let request = tabs.appWindow.control, request.proposal != nil, !request.running { return .review }
        if generating || sending { return .running }
        if providerFailure != nil { return .failed }
        return nil
    }

    func projectStatus(_ project: URL, connection: String) -> ChatWork? {
        var states = Set(work.compactMap { chat, state in
            chat.url == project && chat.connection == connection ? state : nil
        })
        if let current = activeChat, current.url == project, current.connection == connection {
            if let state = status(current) { states.insert(state) }
            if review.pending > 0 { states.insert(.review) }
        }
        let priority: [ChatWork] = [.disconnected, .failed, .review, .paused, .running, .finished]
        return priority.first(where: states.contains)
    }

    func hasWorkRunning(in project: URL?) -> Bool {
        monitors.keys.contains { $0.url == project } || (root == project && generating)
    }

    // One private server owns the database for a project and connection.
    // Keep its pipe open only while the project is visible or a request is running.
    func serverInUse(at project: URL, connection: String) -> Workspace? {
        backgroundServers.first { $0.key.url == project && $0.key.connection == connection }?.value
    }

    func releaseIfIdle(_ server: Workspace) async {
        guard workspace !== server, openingServer !== server,
              !backgroundServers.values.contains(where: { $0 === server }) else { return }
        await server.close()
    }

    func leaveChat() {
        guard let chat = activeChat, let server = workspace else { return }
        guard generating || stopping else {
            work[chat] = status(chat) ?? (review.pending > 0 ? .review : nil)
            return
        }
        let start = transcript.cursor
        work[chat] = .running
        backgroundServers[chat] = server
        monitors[chat] = Task { [weak self] in
            var cursor = start
            var failed = false
            do {
                while !Task.isCancelled {
                    let page = try await server.events(chat.id, after: cursor)
                    guard !Task.isCancelled, self != nil else { return }
                    if let request = page.library {
                        try await self?.serveLibrary(request, chat: chat, server: server)
                        try Task.checkCancellation()
                    }
                    self?.receiveReplies(page.events, in: chat)
                    #if DEBUG
                    DesktopTelemetry.current?.messages.receive(page, on: server, session: chat.id, foreground: false)
                    #endif
                    cursor = page.through
                    for event in page.events {
                        if event.kind == "suspended" { failed = event.reason != "provider_retry_scheduled" }
                        if ["started", "user", "assistant"].contains(event.kind) { failed = false }
                    }
                    if page.more { continue }
                    let state = ChatWork.status(page, failure: failed)
                    if state != .running {
                        await self?.finishMonitoring(chat, on: server, state: state)
                        return
                    }
                    try await Task.sleep(for: .milliseconds(500))
                }
            } catch {
                if !Task.isCancelled {
                    await self?.finishMonitoring(chat, on: server, state: .disconnected)
                }
            }
        }
    }

    private func finishMonitoring(_ chat: SidebarChat, on server: Workspace, state: ChatWork) async {
        guard !Task.isCancelled, backgroundServers[chat] === server else { return }
        monitors[chat] = nil
        backgroundServers[chat] = nil
        libraryGrants[chat] = nil
        work[chat] = state
        if workspace === server { refreshGit() }
        await releaseIfIdle(server)
    }

    func takeOver(_ chat: SidebarChat) {
        monitors.removeValue(forKey: chat)?.cancel()
        backgroundServers[chat] = nil
        work[chat] = nil
    }
}
