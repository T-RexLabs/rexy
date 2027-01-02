import Foundation

public enum FileAccess: String, Codable, CaseIterable, Sendable {
    case readOnly = "plan"
    case editFiles = "edit_files"
    case review
}

/// A dedicated desktop server never connects to or replaces a terminal supervisor.
public actor Workspace {
    // Foundation can shorten /private/var to /var while Rust canonicalizes the same path.
    // Compare the opened directory's filesystem identity, including its volume.
    struct DirectoryID: Equatable, Codable, Sendable {
        private let device: UInt64
        private let inode: UInt64

        init(_ url: URL) throws {
            let path = url.resolvingSymlinksInPath().path
            let attributes = try FileManager.default.attributesOfItem(atPath: path)
            guard attributes[.type] as? FileAttributeType == .typeDirectory,
                  let volume = attributes[.systemNumber] as? NSNumber,
                  let number = attributes[.systemFileNumber] as? NSNumber else {
                throw ClientError("Cannot identify the selected project directory.")
            }
            device = volume.uint64Value
            inode = number.uint64Value
        }
    }

    private struct ServerInfo: Decodable {
        let version: Int
        let workspace: String
    }

    private struct Opened: Decodable {
        let session: String
    }

    private struct Admission: Decodable {
        let messageId: String
    }

    private struct Events: Encodable {
        let session: String
        let after: Int64
    }

    private let connection: Connection
    private let identity = UUID()
    private var ready = Set<String>()

    public nonisolated let providerSlot: String?

    private init(connection: Connection, providerSlot: String?) {
        self.providerSlot = providerSlot
        self.connection = connection
    }

    /// Use the same directory for the server, desktop history and project-relative files.
    public static func projectRoot(_ url: URL) -> URL {
        URL(fileURLWithPath: url.resolvingSymlinksInPath().standardizedFileURL.path, isDirectory: true)
    }

    public static func connect(
        binary: URL, root: URL, state: URL, offline: Bool, profile: ProviderProfile? = nil, chatOnly: Bool = false
    ) async throws -> Workspace {
        let root = projectRoot(root)
        let selected = try DirectoryID(root)
        let channel = try Connection(binary: binary, workspace: root, state: state, offline: offline, profile: profile, chatOnly: chatOnly)
        do {
            let server: ServerInfo = try await channel.call("initialize", ["version": 7])
            guard server.version == 7, try DirectoryID(URL(fileURLWithPath: server.workspace)) == selected else {
                throw ClientError("The server opened a different project or protocol version.")
            }
            return Workspace(connection: channel, providerSlot: profile?.connection)
        } catch {
            await channel.close()
            throw error
        }
    }

    public func catalog(_ session: String, refresh: Bool? = nil) async throws -> ModelCatalog {
        struct Request: Encodable {
            let session: String
            let generation = 1
            let refresh: Bool?
        }
        guard ready.contains(session) else { throw ClientError("Open the conversation first.") }
        return try await connection.call("model.catalog.snapshot", Request(session: session, refresh: refresh))
    }

    public func selectModel(_ model: ModelCatalog.Entry, in session: String, effort: String? = nil) async throws -> ModelCatalog {
        struct Result: Decodable { let model: String }
        guard ready.contains(session), !model.id.isEmpty else { throw ClientError("Choose an available model.") }
        var request = ["session": session, "model": model.id, "connection": model.connection]
        request["reasoning_effort"] = effort
        let receipt: Result = try await connection.call("model.select", request)
        guard receipt.model == model.id else { throw ClientError("Rexy did not confirm the selected model.") }
        return try await catalog(session)
    }

    public func sessions() async throws -> [Session] {
        try await connection.call("session.catalog", Optional<String>.none)
    }

    @discardableResult
    public func open(_ id: String, defaultAccess: FileAccess = .readOnly) async throws -> FileAccess {
        let result: Opened = try await connection.call("session.open", ["session": id])
        guard result.session == id else {
            throw ClientError("The server opened a different session.")
        }
        let page = try await events(id, after: 0)
        if let access = FileAccess(rawValue: page.mode ?? "") {
            ready.insert(id)
            return access
        }
        guard page.mode == "work" else { throw ClientError("Unknown conversation access.") }
        // A fresh server session must drop command access before it can accept messages.
        try await changeAccess(.readOnly, in: id)
        if defaultAccess != .readOnly { try await changeAccess(defaultAccess, in: id) }
        ready.insert(id)
        return defaultAccess
    }

    private func changeAccess(_ access: FileAccess, in id: String) async throws {
        let mode: String = try await connection.call("session.mode", ["session": id, "mode": access.rawValue])
        guard mode == access.rawValue else { throw ClientError("File access was not confirmed.") }
    }

    public func setAccess(_ access: FileAccess, in id: String) async throws {
        guard ready.contains(id) else { throw ClientError("Open the conversation first.") }
        try await changeAccess(access, in: id)
    }

    public func answerLibrary(_ request: EventPage.LibraryRequest, in id: String, result: String? = nil) async throws -> Bool {
        var input = ["session": id, "message_id": request.message, "action": request.action]
        input["result"] = result
        let receipt: [String: Bool] = try await connection.call("desktop.library_v1", input)
        return receipt["accepted"] == true
    }

    public func send(_ prompt: Prompt, to id: String, propose: Bool = false, afterCurrent: Bool = false, libraryWrite: Bool? = nil) async throws {
        guard ready.contains(id) else {
            throw ClientError("Open the conversation before sending.")
        }
        if libraryWrite != nil && (propose || afterCurrent) { throw ClientError("Send Library requests as a new message.") }
        if propose { try await enterReview(id) }
        struct Message: Encodable {
            let session: String
            let message_id: String
            let text: String
            let images: [String]?
            let write: Bool?
            let after_current: Bool?
        }
        let method = libraryWrite != nil ? "desktop.send_library_v1" : prompt.images.isEmpty
            ? (afterCurrent ? "session.send_after" : "session.send")
            : "session.send_images"
        let input = Message(session: id, message_id: prompt.id, text: prompt.text,
                            images: prompt.images.isEmpty ? nil : prompt.images,
                            write: libraryWrite, after_current: prompt.images.isEmpty || libraryWrite != nil ? nil : afterCurrent)
        let receipt: Admission = try await connection.call(method, input)
        guard receipt.messageId == prompt.id else {
            throw ClientError("Message admission could not be confirmed.")
        }
    }

    public struct WaitingMessage: Decodable, Identifiable, Equatable, Sendable {
        public let ordinal: Int64
        public let revision: Int64
        public let text: String
        public let deferred: Bool?
        public var id: Int64 { ordinal }
    }

    public func queue(_ session: String) async throws -> [WaitingMessage] {
        try await connection.call("session.queue", ["session": session])
    }

    public func revise(_ item: WaitingMessage, in session: String, text: String?) async throws -> [WaitingMessage] {
        struct Revision: Encodable {
            let session: String
            let ordinal: Int64
            let revision: Int64
            let change: [String: String]
        }
        let change = try text.map { ["action": "edit", "text": try Prompt($0).text] } ?? ["action": "withdraw"]
        let request = Revision(session: session, ordinal: item.ordinal, revision: item.revision, change: change)
        return try await connection.call("session.queue_revise", request)
    }

    public func resume(_ session: String) async throws -> Bool {
        let receipt: Receipt = try await connection.call("session.resume", ["session": session])
        return receipt.accepted
    }

    public func interrupt(_ session: String) async throws -> Bool {
        let receipt: Receipt = try await connection.call("session.interrupt", ["session": session])
        return receipt.accepted
    }

    #if DEBUG
    public struct Timing: Decodable, Sendable {
        public let input: Int64
        public let operation: String
        public let end: UInt64
        public let duration: UInt64
        public let failed: Bool
        public let counts: [String: Int]?
    }

    // Optional on older servers. Diagnostics must never change admission or retry a message.
    public func timings(_ session: String, through: Int64, finish: Bool) async -> [Timing] {
        struct Request: Encodable {
            let session: String
            let through: Int64
            let finish: Bool
        }
        let params = Request(session: session, through: through, finish: finish)
        return (try? await connection.call("desktop.timings_v1", params)) ?? []
    }
    #endif

    public func events(_ id: String, after cursor: Int64) async throws -> EventPage {
        try await connection.call("session.events", Events(session: id, after: cursor))
    }

    private struct EditKey: Encodable {
        let session: String
        let id: Int64
        let digest: String?
    }

    private struct Decision: Encodable {
        let session: String
        let id: Int64
        let digest: String
        let approve: Bool
    }

    private struct Receipt: Decodable { let accepted: Bool }
    private struct TaskPage: Decodable { let edits: [EditSummary] }

    public func editHistory(_ session: String, before: Int64?) async throws -> EditHistoryPage {
        struct Query: Encodable {
            let session: String
            let before: Int64?
        }
        guard ready.contains(session) else { throw ClientError("Open the conversation before browsing changes.") }
        return try await connection.call("edit.history", Query(session: session, before: before))
    }

    public func edits(_ session: String, source: Int64) async throws -> [EditSummary] {
        struct Query: Encodable {
            let session: String
            let source: Int64
        }
        let result: TaskPage = try await connection.call("edit.task_list", Query(session: session, source: source))
        return result.edits
    }

    public func savedDiff(_ session: String, edit: EditSummary) async throws -> String {
        guard ready.contains(session), !edit.digest.isEmpty else {
            throw ClientError("Open the conversation before inspecting an edit.")
        }
        let key = EditKey(session: session, id: edit.id, digest: nil)
        let diff: String = try await connection.call("edit.diff", key)
        guard !diff.isEmpty else { throw ClientError("The diff is unavailable.") }
        return diff
    }

    public func review(_ session: String, edit: EditSummary) async throws -> ReviewedEdit {
        let diff = try await savedDiff(session, edit: edit)
        // A failed check must still allow inspection and rejection of the saved diff.
        var base = ReviewedEdit.Base.unavailable
        if edit.state == .pending {
            let check = EditKey(session: session, id: edit.id, digest: edit.digest)
            base = (try? await connection.call("edit.check_base", check)) ?? .unavailable
        }
        return ReviewedEdit(session: session, edit: edit, diff: diff, connection: identity, base: base)
    }

    public func decide(_ review: ReviewedEdit, approve: Bool) async throws {
        guard !approve || review.base == .current else {
            throw ClientError("Recheck this proposal against the current files before applying.")
        }
        guard ready.contains(review.session), review.connection == identity, review.edit.state == .pending else {
            throw ClientError("Reopen the current pending diff before deciding.")
        }
        let input = Decision(session: review.session, id: review.edit.id,
                             digest: review.edit.digest, approve: approve)
        let receipt: Receipt = try await connection.call("edit.decide", input)
        guard receipt.accepted else { throw ClientError("The decision was not accepted.") }
        // Acceptance is not evidence that the file changed. Reload the server's edit state.
    }

    public func close() async {
        ready.removeAll()
        await connection.close()
    }
}

extension Workspace {
    public func rename(_ id: String, title: String) async throws {
        struct Title: Decodable { let title: String }
        let result: Title = try await connection.call("session.rename", ["session": id, "title": title])
        guard !result.title.isEmpty else { throw ClientError("Rexy did not confirm the new title.") }
    }
}

extension Workspace {
    public func enterReview(_ id: String) async throws {
        try await setAccess(.review, in: id)
    }

    public struct ContextUsage: Decodable, Sendable {
        public let inputTokens: Int?
        public let memory: Int
    }

    public func latestContext(_ id: String) async throws -> ContextUsage {
        try await connection.call("session.context", ["session": id])
    }

    public func contextUsage(_ id: String) async throws -> Int? {
        try await latestContext(id).inputTokens
    }
}

public struct FileChange: Decodable, Identifiable, Sendable {
    public var id: String { path }
    public let path: String
    public let blocked: String?
    public let digest: String?
    public let blocks: [String]?
    public let status: String?
}

public struct UndoTarget: Encodable, Sendable {
    let kind: String
    let id: Int64?
    let path: String?
    let digest: String?
    let section: Int?
    private(set) var source: Int64?
    private(set) var ids: [Int64]?

    public init(source: Int64, edits: [EditSummary]) {
        kind = "request"
        self.source = source
        ids = edits.map(\.id)
        id = nil
        path = nil
        digest = nil
        section = nil
    }

    public init(edit: EditSummary) {
        kind = "edit"
        id = edit.id
        path = nil
        digest = edit.digest
        section = nil
    }

    public init?(file: FileChange, section: Int? = nil) {
        guard let digest = file.digest, file.blocked == nil else { return nil }
        kind = "file"
        id = nil
        path = file.path
        self.digest = digest
        self.section = section
    }
}

extension Workspace {
    public func changes(_ session: String) async throws -> [FileChange] {
        guard ready.contains(session) else { throw ClientError("Open the conversation first.") }
        return try await connection.call("edit.changes", ["session": session])
    }

    // A prior visit is a read-only comparison. Never open, create, or enable
    // decisions on that session as a side effect of reading the summary.
    public func earlierChanges(_ session: String) async throws -> [FileChange] {
        guard try await sessions().contains(where: { $0.id == session }) else {
            throw ClientError("These earlier changes are unavailable in this project.")
        }
        return try await connection.call("edit.changes", ["session": session])
    }

    public func undo(_ target: UndoTarget, in session: String, request: UUID = UUID()) async throws -> Int64 {
        struct Undo: Encodable {
            let session: String
            let target: UndoTarget
            let request: String
        }
        struct Response: Decodable { let id: Int64 }
        guard ready.contains(session) else { throw ClientError("Open the conversation first.") }
        let input = Undo(session: session, target: target, request: request.uuidString.replacingOccurrences(of: "-", with: ""))
        let response: Response = try await connection.call("edit.undo", input)
        return response.id
    }
}

extension Workspace {
    /// Read saved web tool results on demand. This performs no network lookup.
    public func pageTitles(session: String, operations: [Event]) async -> [URL: String] {
        struct Lookup: Encodable { let session: String; let sequence: Int64 }
        var result = [URL: String]()
        for event in operations where event.name == "web.search" || event.name == "web.fetch" {
            if Task.isCancelled { break }
            let key = Lookup(session: session, sequence: event.sequence)
            guard let output: String = try? await connection.call("session.tool_output", key) else { continue }
            let fetch = event.name == "web.fetch"
            result.merge(Self.recordedTitles(output, fetch: fetch)) { old, new in fetch ? new : old }
        }
        return result
    }

    nonisolated static func recordedTitles(_ output: String, fetch: Bool) -> [URL: String] {
        struct ResultText: Decodable { let source: String; let text: String }
        guard let record = try? JSONDecoder().decode(ResultText.self, from: Data(output.utf8)),
              record.source == "web" else { return [:] }
        let prefix = fetch ? "# " : "Title: "
        let lines = record.text.components(separatedBy: "\n")
        var titles = [URL: String]()
        // Never interpret strings embedded in a fetched page body as citations.
        for index in lines.indices.prefix(fetch ? 1 : lines.count) {
            guard lines[index].hasPrefix(prefix), index + 1 < lines.count,
                  lines[index + 1].hasPrefix("URL: "),
                  let url = URL(string: String(lines[index + 1].dropFirst(5))),
                  let key = pageKey(url) else { continue }
            let title = lines[index].dropFirst(prefix.count).trimmingCharacters(in: .whitespaces)
            if !title.isEmpty { titles[key] = String(title.prefix(300)) }
        }
        return titles
    }

    public nonisolated static func pageKey(_ url: URL) -> URL? {
        guard var parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              ["http", "https"].contains(parts.scheme?.lowercased()), parts.host != nil,
              parts.user == nil, parts.password == nil else { return nil }
        parts.fragment = nil
        if parts.path.isEmpty { parts.path = "/" }
        return parts.url
    }
}


extension Workspace {
    public struct CheckboxStatus: Decodable, Sendable {
        public let active: Bool
        public let action: String?
        public let checked: Bool?
        public let remaining: Int?
    }

    public enum CheckboxStep: String, Sendable {
        case claim, cancel, stale, on, off, uncertain
    }

    public func requestCheckbox(_ prompt: Prompt, in session: String) async throws {
        guard ready.contains(session), prompt.images.isEmpty else { throw ClientError("Open the conversation first.") }
        let receipt: Admission = try await connection.call("desktop.send_checkbox_v1",
            ["session": session, "message_id": prompt.id, "text": prompt.text])
        guard receipt.messageId == prompt.id else { throw ClientError("Couldn’t confirm the request.") }
    }

    public func checkbox(_ step: CheckboxStep, in session: String, message: String,
                         action: String? = nil) async throws -> CheckboxStatus {
        var request = ["session": session, "message_id": message, "step": step.rawValue]
        request["action"] = action
        return try await connection.call("desktop.checkbox_v1", request)
    }
}


extension Workspace {
    public enum ControlReply: String, Sendable { case claim, verified, cancel, stale, uncertain }
    public struct ControlReceipt: Decodable, Sendable {
        public let active: Bool
        public let action: String?
        public let index: Int?
        public let remaining: Int?
    }

    public func requestControls(_ prompt: Prompt, roles: [ControlRole], in session: String) async throws {
        struct Input: Encodable {
            let session: String
            let message_id: String
            let text: String
            let roles: [ControlRole]
        }
        guard ready.contains(session), prompt.images.isEmpty, (1...5).contains(roles.count) else {
            throw ClientError("Open a conversation and select up to five controls.")
        }
        let receipt: Admission = try await connection.call("desktop.send_controls_v1",
            Input(session: session, message_id: prompt.id, text: prompt.text, roles: roles))
        guard receipt.messageId == prompt.id else { throw ClientError("Couldn’t confirm the request.") }
    }

    public func control(_ step: ControlReply, in session: String, message: String,
                        action: String?, index: Int) async throws -> ControlReceipt {
        struct Reply: Encodable {
            let session: String
            let message_id: String
            let action: String?
            let index: Int
            let step: String
        }
        return try await connection.call("desktop.control_v1",
            Reply(session: session, message_id: message, action: action, index: index, step: step.rawValue))
    }
}

extension Workspace {
    public nonisolated func projectNotes(in session: String) -> ProjectNotes {
        ProjectNotes(session: session, workspace: self)
    }

    func applyNote(_ session: String, change: ProjectNotes.Change) async throws -> ProjectNotes.Saved {
        struct Apply: Encodable {
            let session: String
            let request: String
            let change: ProjectNotes.Change
        }
        guard ready.contains(session) else { throw ClientError("Open the conversation first.") }
        return try await connection.call("desktop.save_note_v1",
            Apply(session: session, request: UUID().uuidString, change: change))
    }

    private struct Browse: Encodable {
        let session: String
        let operation: String
        let arguments: ProjectNotes.Arguments
    }

    func browse<Result: Decodable & Sendable>(
        _ session: String, _ operation: String, _ arguments: ProjectNotes.Arguments
    ) async throws -> Result {
        guard ready.contains(session) else { throw ClientError("Open the conversation first.") }
        return try await connection.call("knowledge.browse",
            Browse(session: session, operation: operation, arguments: arguments))
    }
}

extension Workspace {
    private struct Facts: Encodable {
        let session: String
        let action: FactAction
    }

    public func facts(_ query: FactQuery, in session: String) async throws -> FactPage {
        guard ready.contains(session) else { throw ClientError("Open the conversation first.") }
        return try await connection.call("desktop.facts", Facts(session: session, action: FactAction(query)))
    }

    public func changeFact(_ change: FactChange, in session: String) async throws {
        struct Receipt: Decodable { let changed: Bool }
        guard ready.contains(session) else { throw ClientError("Open the conversation first.") }
        let receipt: Receipt = try await connection.call("desktop.facts", Facts(session: session, action: FactAction(change)))
        guard receipt.changed else { throw ClientError("Refresh and check this fact.") }
    }
}
