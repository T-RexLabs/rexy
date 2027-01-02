import RexyClient
import SwiftUI

/// A move starts a new server session under the destination's file authority.
/// Keep only the conversation text for display. Tools, approval IDs, credentials
/// and images stay in the source ledger.
struct EarlierChat: Codable, Equatable, Identifiable {
    struct Line: Codable, Equatable {
        let user: Bool
        let text: String
    }
    let id: String
    let path: String
    let name: String
    let title: String
    let pending: Int
    let lines: [Line]

    static let marker = "\n\nEarlier conversation for context only (previous project access has ended):\n"

    // A moved chat has no provider turns in its new session. Reuse an
    // intact exchange only when it fits inside the disclosed context.
    func lastExchange(in context: String) -> String? {
        guard lines.count >= 2, let answer = lines.last, !answer.user else { return nil }
        let question = lines[lines.count - 2]
        guard question.user, !question.text.isEmpty, !answer.text.isEmpty else { return nil }
        let pair = "User: " + question.text + "\nRexy: " + answer.text
        guard context.hasSuffix(pair) else { return nil }
        return "User: " + DesktopAction.userText(question.text) +
            "\nRexy: " + answer.text
    }

    static func visibleText(_ text: String, prior: [EarlierChat]) -> String {
        let prompt = DesktopAction.userText(text)
        guard !prior.isEmpty, let markerRange = prompt.range(of: marker, options: .backwards),
              prompt[markerRange.upperBound...] == excerpt(prior) else { return text }
        return String(prompt[..<markerRange.lowerBound])
    }

    private static let maxMessages = 8
    private static let maxBytes = 1800

    static func hasOmissions(_ prior: [EarlierChat]) -> Bool {
        let lines = prior.lazy.flatMap(\.lines).prefix(maxMessages + 1)
        guard lines.count <= maxMessages else { return true }
        return lines.map { ($0.user ? "User: " : "Rexy: ") + $0.text }
            .joined(separator: "\n").utf8.count > maxBytes
    }

    static func excerpt(_ prior: [EarlierChat]) -> String {
        let lines = prior.lazy.flatMap(\.lines).suffix(maxMessages).map { ($0.user ? "User: " : "Rexy: ") + $0.text }
        let bytes = lines.joined(separator: "\n").utf8.suffix(maxBytes)
        return String(decoding: bytes.drop(while: { $0 & 0xC0 == 0x80 }), as: UTF8.self)
    }

    static func archiveURL(_ id: String, connection: String, sessions: URL) throws -> URL {
        guard UUID(uuidString: id) != nil, !connection.isEmpty,
              connection.allSatisfy({ $0.isLetter || $0.isNumber || "-_".contains($0) }) else {
            throw ClientError("Invalid conversation reference.")
        }
        let base = sessions.deletingLastPathComponent()
            .appendingPathComponent("ConversationMoves", isDirectory: true)
            .appendingPathComponent(connection, isDirectory: true)
        return base.appendingPathComponent(id + ".json", isDirectory: false)
    }

    static func read(_ id: String, connection: String, sessions: URL) throws -> [EarlierChat] {
        guard UUID(uuidString: id) != nil else { return [] }
        let file = try archiveURL(id, connection: connection, sessions: sessions)
        guard FileManager.default.fileExists(atPath: file.path) else { return [] }
        return try JSONDecoder().decode([EarlierChat].self, from: Data(contentsOf: file))
    }
}

extension DesktopModel {
    func archiveURL(_ id: String, connection: String) throws -> URL {
        try EarlierChat.archiveURL(id, connection: connection, sessions: sessionsDirectory())
    }

    func earlierChats(_ id: String, connection: String? = nil) throws -> [EarlierChat] {
        try EarlierChat.read(id, connection: connection ?? connectionKey, sessions: sessionsDirectory())
    }

    func saveMove(to id: String, connection: String) async throws {
        guard let sessionID, let root, let workspace else { throw ClientError("Open the conversation first.") }
        // Fetch the final page even if the polling loop has not seen the last reply.
        var history = transcript
        var page: EventPage
        repeat {
            page = try await workspace.events(sessionID, after: history.cursor)
            history.receive(page)
        } while page.more
        let lines = history.messages.compactMap { event -> EarlierChat.Line? in
            guard let text = event.text, event.kind == "user" || event.kind == "assistant" else { return nil }
            let user = event.kind == "user"
            let message = user ? EarlierChat.visibleText(text, prior: previous) : text
            return EarlierChat.Line(user: user, text: message)
        }
        var entries = previous
        let pending = page.edits?.filter { $0.state == .pending }.count ?? review.pending
        if !lines.isEmpty || pending > 0 {
            entries.append(EarlierChat(id: sessionID, path: root.path, name: hasProject ? projectName : "Chats",
                                       title: title, pending: pending, lines: lines))
        }
        guard !entries.isEmpty else { return }
        guard connection == connectionKey else { throw ClientError("Keep the original provider when moving a chat.") }
        try writeEarlier(entries, to: id, connection: connection)
    }

    func writeEarlier(_ entries: [EarlierChat], to id: String, connection: String) throws {
        guard !entries.isEmpty else { return }
        let file = try archiveURL(id, connection: connection)
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o700])
        try JSONEncoder().encode(entries).write(to: file, options: [.atomic])
    }

    // Quoting is an explicit text edit. The user can inspect and remove
    // every line in the composer before anything leaves the Mac.
    func quoteEarlier(_ line: EarlierChat.Line) {
        let text = line.user ? (UserMessage.summary(line.text, offline: offline) ?? line.text) : line.text
        let quote = text.components(separatedBy: "\n").map { "> " + $0 }.joined(separator: "\n")
        let proposed = (draft.isEmpty ? "" : draft + "\n\n") + quote + "\n\n"
        guard message(with: annotations, draft: proposed).utf8.count <= 4096 else {
            error = "This message is too long to quote. Select and copy the part you need."
            return
        }
        draft = proposed
        composerRequest = UUID()
    }

    // Display the exact excerpt before the first send. Never truncate the new request.
    var continuation: String {
        guard !offline, transcript.messages.isEmpty, !previous.isEmpty else { return "" }
        return EarlierChat.excerpt(previous)
    }
}

struct PreviousConversation: View {
    @EnvironmentObject private var model: DesktopModel

    let fonts: FlightDeck.TypeScale.Conversation
    @FocusState private var searchingQuotes: Bool
    @State private var choosingQuote = false
    @State private var query = ""

    var body: some View {
        ForEach(Array(model.previous.enumerated()), id: \.element.id) { segment, chat in
            // Reserve negative positions for earlier messages. Server events use positive sequences.
            let offset = model.previous.prefix(segment).reduce(0) { $0 + $1.lines.count }
            VStack(alignment: .leading, spacing: 18) {
                HStack {
                    Text("Earlier in " + (chat.name == "No project" ? "Chats" : chat.name))
                    if chat.pending > 0 {
                        Button("Open original review") { model.openOriginalReview(chat) }
                    }
                    Hairline()
                }
                .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                ForEach(chat.lines.indices, id: \.self) { index in
                    let line = chat.lines[index]
                    let position = -Int64(offset + index + 1)
                    Group {
                        if line.user {
                            UserMessage(text: line.text, offline: model.offline, fonts: fonts)
                        } else {
                            VStack(alignment: .leading, spacing: TranscriptProse.spacing) {
                                RexyWordmark().foregroundStyle(FlightDeck.text)
                                Text(AssistantText.render(line.text, fonts: fonts, projectLinks: false))
                                    .lineSpacing(fonts.lineSpacing)
                            }
                        }
                    }
                    .background {
                        if model.messageLocation?.sequence == position {
                            RoundedRectangle(cornerRadius: FlightDeck.Radius.row)
                                .fill(FlightDeck.accent.opacity(0.10)).padding(-5)
                        }
                    }
                    .contextMenu {
                        Button("Quote in reply") { model.quoteEarlier(line) }.disabled(model.busy)
                    }
                    .id(position)
                }
            }
            .font(fonts.body).textSelection(.enabled)
        }
        if !model.continuation.isEmpty {
            let limited = EarlierChat.hasOmissions(model.previous)
            Toggle(limited ? "Include recent excerpt only" : "Include previous messages",
                   isOn: $model.includePrevious)
                .font(FlightDeck.TypeScale.secondary)
            if let request = model.latestDiscussion {
                Button { model.review.preparing = request } label: {
                    Label("Prepare changes…", systemImage: "arrow.triangle.branch")
                }
                .buttonStyle(.plain).foregroundStyle(FlightDeck.muted)
                .font(FlightDeck.TypeScale.secondary)
                .disabled(model.busy || model.disconnected || model.generating || model.paused)
            }
            if limited {
                Button("Quote earlier message…") {
                    query = ""
                    choosingQuote = true
                }
                .buttonStyle(.plain)
                .foregroundStyle(FlightDeck.accent)
                .disabled(model.busy)
                .popover(isPresented: $choosingQuote) { quotes }
            }
            DisclosureGroup("Preview context") {
                Text(verbatim: model.continuation).textSelection(.enabled)
            }
            .font(FlightDeck.TypeScale.secondary)
        }
    }

    private var quotes: some View {
        let lines = model.previous.flatMap(\.lines).filter {
            query.isEmpty || $0.text.localizedCaseInsensitiveContains(query)
        }
        return VStack(alignment: .leading) {
            TextField("Search earlier messages", text: $query)
                .focused($searchingQuotes)
                .onAppear { searchingQuotes = true }
                .onExitCommand { choosingQuote = false }
            if lines.isEmpty { Text("No matching messages").foregroundStyle(FlightDeck.muted) }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 10) {
                    ForEach(lines.indices, id: \.self) { index in
                        let line = lines[index]
                        Button {
                            choosingQuote = false
                            model.quoteEarlier(line)
                        } label: {
                            VStack(alignment: .leading, spacing: 3) {
                                Text(line.user ? "You" : "Rexy").foregroundStyle(FlightDeck.muted)
                                Text(verbatim: line.text).lineLimit(3).multilineTextAlignment(.leading)
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        Hairline()
                    }
                }
            }
        }
        .font(FlightDeck.TypeScale.secondary)
        .padding(12)
        .frame(width: 340, height: 300)
    }
}

extension DesktopModel {
    func moveBackground(_ source: SidebarChat, to folder: URL) {
        let target = Workspace.projectRoot(folder)
        guard !busy, source.url != target, let item = projects[source.url.path],
              item.connectionKey == source.connection,
              let row = item.rows.first(where: { $0.id == source.id }),
              item.relocated?.contains(source.id) != true else { return }
        if status(source) == .running || status(source) == .paused {
            error = "Finish this request before moving the conversation."
            return
        }
        if source.url == root && source.id == sessionID { moveConversation(to: target); return }
        if let existing = projects[target.path], existing.connectionKey != source.connection {
            error = "This project uses a different connection. Open the chat to move it with its original connection."
            return
        }
        guard confirmTerminalClosure([source]) else { return }
        organizing = true
        Task {
            defer { organizing = false }
            do {
                let id = UUID().uuidString
                let entries = try await backgroundEntries(source, item: item, title: row.name)
                try writeEarlier(entries, to: id, connection: source.connection)
                var destination = projects[target.path] ?? ProjectHistory()
                destination.connection = item.connection
                if let slot = item.providerSlot(for: source.id) { destination.route(id, to: slot) }
                destination.provider = item.provider
                if destination.localOnly == nil { destination.localOnly = item.localOnly }
                destination.receive(row, as: id)
                if item.isUnread(source.id, connection: source.connection) {
                    destination.setUnread(true, for: id, connection: source.connection)
                }
                if item.pinned.contains(source.id) { destination.pinned.insert(id) }
                if item.archived.contains(source.id) { destination.archived.insert(id) }
                transferDraft(source, to: target, id: id)
                var updated = projects
                if updated[source.url.path]?.relocated == nil { updated[source.url.path]?.relocated = [] }
                updated[source.url.path]?.relocated?.insert(source.id)
                updated[source.url.path]?.setUnread(false, for: source.id, connection: source.connection)
                updated[source.url.path]?.pinned.remove(source.id)
                updated[source.url.path]?.archived.remove(source.id)
                updated[target.path] = destination
                projects = updated
                if !recent.contains(target) { recent.append(target) }
                checkpointDrafts()
            } catch { self.error = error.localizedDescription }
        }
    }

    // A round trip can expose both the original and the returned conversation
    // after a sidebar reset. Send each selected visit to the store only once.
    func deletionVisits(for sources: [SidebarChat], in item: ProjectHistory) async throws -> [SidebarChat] {
        let selected = Set(sources)
        var visits = Set(sources.filter { !item.isIncoming($0.id) })
        for source in sources {
            let prior = try earlierChats(source.id, connection: source.connection)
            for (index, earlier) in prior.enumerated() {
                let visit = SidebarChat(url: URL(fileURLWithPath: earlier.path, isDirectory: true),
                                        id: earlier.id, connection: source.connection)
                if selected.contains(visit) || visits.contains(visit) { continue }
                let project = projects[earlier.path]
                if project?.relocated?.contains(earlier.id) != true {
                    // An independently listed chat must be explicitly selected.
                    if project?.connectionKey == visit.connection,
                       project?.rows.contains(where: { $0.id == visit.id }) == true { continue }
                    // Without a move marker require both the same chain and an
                    // exact transcript from the registered, owned source ledger.
                    let prefix = try earlierChats(visit.id, connection: visit.connection)
                    guard !earlier.lines.isEmpty, prefix.elementsEqual(prior.prefix(index)),
                          let record = try await storedVisit(visit, prior: prefix, title: earlier.title),
                          record.lines == earlier.lines, record.pending == 0 else {
                        throw ClientError("The earlier chat in “\(earlier.name)” changed. Check its history before deleting.")
                    }
                }
                guard visit != activeChat, monitors[visit] == nil else {
                    throw ClientError("Close the original review before deleting this conversation.")
                }
                visits.insert(visit)
            }
        }
        return Array(visits)
    }

    private func backgroundEntries(_ source: SidebarChat, item: ProjectHistory, title: String) async throws -> [EarlierChat] {
        var entries = try earlierChats(source.id, connection: source.connection)
        if !item.isIncoming(source.id), let visit = try await storedVisit(source, prior: entries, title: title) {
            entries.append(visit)
        }
        return entries
    }

    private func storedVisit(_ source: SidebarChat, prior entries: [EarlierChat], title: String) async throws -> EarlierChat? {
        var lines: [EarlierChat.Line] = []
        var cursor: Int64 = 0
        var pending = false
        while true {
            let page = try await StoredMessages.read(binary: serverURL(), sessions: sessionsDirectory(), project: source.url,
                                                     connection: source.connection, id: source.id, after: cursor)
            for event in page.events {
                guard let text = event.text else { continue }
                let user = event.kind == "user"
                lines.append(.init(user: user, text: user ? EarlierChat.visibleText(text, prior: entries) : text))
            }
            pending = page.pending
            if !page.more { break }
            cursor = page.through
        }
        guard !lines.isEmpty || pending else { return nil }
        return EarlierChat(id: source.id, path: source.url.path, name: projectLabel(source.url),
                           title: title, pending: pending ? 1 : 0, lines: lines)
    }
}
