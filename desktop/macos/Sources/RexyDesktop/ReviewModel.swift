import Foundation
import Observation
import RexyClient

/// Presentation state belongs to one open conversation. The ledger owns all decisions.
@MainActor
@Observable
final class ReviewModel {
    enum Section { case edits, history, summary }

    var split = false
    var showingDraft = false {
        didSet { if !showingDraft { attachmentFocus = nil } }
    }
    var attachmentFocus: UUID?
    var returningToTab: UUID?
    var highlightedNote: UUID?
    var preparing: Discussion?
    var revision: EditSummary?
    private var feedback: [Int64: (digest: String, text: String)] = [:]

    func feedback(for edit: EditSummary) -> String {
        guard let entry = feedback[edit.id], entry.digest == edit.digest else { return "" }
        return entry.text
    }

    func setFeedback(_ text: String, for edit: EditSummary) {
        feedback[edit.id] = text.isEmpty ? nil : (edit.digest, text)
    }

    var section = Section.edits
    var access: FileAccess = .readOnly
    var enabled: Bool { access == .review }
    private(set) var items: [EditSummary] = []
    private var recent = [EditSummary]()
    // Older pages already carry their source. Loading one must not restart
    // attribution requests for every visible message.
    var recentIDs: [Int64] { recent.map(\.id) }
    private(set) var historyBefore: Int64?
    private(set) var historyIssue: String?
    private(set) var fetchingHistory = false
    private var historyHead: Int64?
    var historyQuery = ""
    var historyFilter = ChangeHistory.Filter.all

    // Only the event stream can supply pending decisions. History extends the
    // resolved tail without treating old applications as new preview updates.
    func loadHistory(session: String, on server: Workspace, more: Bool = false) async {
        guard !fetchingHistory, !more || historyBefore != nil else { return }
        fetchingHistory = true
        historyIssue = nil
        defer { fetchingHistory = false }
        let cursor = more ? historyBefore : nil
        do {
            let page = try await server.editHistory(session, before: cursor)
            try Task.checkCancellation()
            var seen = Set(items.map(\.id))
            var additional = [EditSummary]()
            var attribution = sources
            for row in page.entries {
                let edit = row.edit
                if let source = row.source { attribution[edit.id] = source }
                guard edit.state != .pending && edit.state != .applying,
                      seen.insert(edit.id).inserted else { continue }
                if edit.state == .applied { applied.insert(edit.id) }
                additional.append(edit)
            }
            if sources != attribution { sources = attribution }
            if !additional.isEmpty { items += additional }
            // Preserve a previously loaded tail only if the pages overlap.
            if more || !page.entries.contains(where: { $0.edit.id == historyHead }) {
                historyBefore = page.before
            }
            if !more { historyHead = page.entries.first?.edit.id }
        } catch {
            if !Task.isCancelled { historyIssue = error.localizedDescription }
        }
    }

    private func replaceRecent(_ latest: [EditSummary]) {
        recent = latest
        let ids = Set(latest.map(\.id))
        items = latest + items.filter {
            (historyHead != nil || $0.id == selected) &&
            $0.state != .pending && $0.state != .applying && !ids.contains($0.id)
        }
    }
    private(set) var selected: Int64?
    private(set) var focusLine: Int?
    private(set) var displayed: ReviewedEdit?
    private(set) var diff: UnifiedDiff?
    private(set) var deciding = false
    var reversing = false
    var update = UUID()
    private var receivedHistory = false
    private var applied = Set<Int64>()

    var changedOutside = Set<String>()
    private(set) var loading = false
    private(set) var issue: String?
    private(set) var waiting: String?
    private(set) var responseWithoutEdit: Event?
    private(set) var sources: [Int64: Int64] = [:]
    private var blocked: [Int64: ReviewedEdit.Base] = [:]
    private var lookup = UUID()

    private(set) var alternatives: [Int64: String] = [:]

    var competingIDs: [Int64] {
        recent.filter { edit in
            recent.contains { other in
                guard other.id != edit.id, other.path == edit.path else { return false }
                if other.state == .pending && edit.state == .pending { return true }
                guard let request = sources[edit.id] else { return false }
                return sources[other.id] == request
            }
        }.map(\.id)
    }

    // Only fetch a saved diff for ambiguous rows. The selected approval and
    // its live base check remain independent of these read-only previews.
    func describeAlternatives(session: String, on server: Workspace) async {
        let ids = Set(competingIDs)
        var previews = alternatives.filter { ids.contains($0.key) }
        for edit in recent where ids.contains(edit.id) && previews[edit.id] == nil {
            guard !Task.isCancelled else { return }
            if let diff = try? await server.savedDiff(session, edit: edit) {
                previews[edit.id] = Self.sample(UnifiedDiff(diff))
            }
        }
        guard !Task.isCancelled, Set(competingIDs) == ids else { return }
        alternatives = previews
    }

    static func sample(_ diff: UnifiedDiff) -> String? {
        // A shared opening line (for example "button {") can hide the actual difference.
        guard let start = diff.lines.firstIndex(where: {
            $0.style == .added && !$0.text.dropFirst().trimmingCharacters(in: .whitespaces).isEmpty
        }) ?? diff.lines.firstIndex(where: { $0.style == .removed }) else { return nil }
        let style = diff.lines[start].style
        let text = diff.lines[start...].prefix(3).prefix { $0.style == style }
            .map { $0.text.dropFirst().trimmingCharacters(in: .whitespacesAndNewlines) }
            .joined(separator: " ")
        let prefix = style == .added ? "+ " : "− "
        return prefix + text.prefix(100) + (text.count > 100 ? "…" : "")
    }

    var pending: Int { items.filter { $0.state == .pending }.count }
    var current: EditSummary? { items.first { $0.id == selected } }

    // Comparing against all seen IDs avoids replaying old edits when the 32-row window shifts.
    func newApplications() -> Bool {
        let ids = Set(items.filter { $0.state == .applied }.map(\.id))
        let changed = receivedHistory && !ids.isSubset(of: applied)
        receivedHistory = true
        applied.formUnion(ids)
        return changed
    }

    // Each undo is itself reversible. Walk the recorded chain to find the
    // current action, including after relaunch or an approved reversal.
    func reversal(of edit: EditSummary) -> (target: EditSummary, undone: Bool) {
        var target = edit
        var undone = false
        while let next = items.first(where: {
            $0.state == .applied && $0.id > target.id &&
                ($0.undoOf == target.id || $0.undoEdits?.contains(target.id) == true)
        }) {
            target = next
            undone.toggle()
        }
        return (target, undone)
    }

    // Keep the observed mismatch separate from the server's pending decision.
    func status(_ edit: EditSummary) -> String {
        if edit.state == .applied && reversal(of: edit).undone { return "Undone" }
        guard edit.state == .pending, let base = blocked[edit.id] else { return edit.state.label }
        return base == .unavailable ? "Check required" : "Out of date"
    }

    func warning(_ edit: EditSummary) -> String? {
        guard edit.state == .pending else { return nil }
        switch blocked[edit.id] {
        case .filesChanged: return "The files no longer match this proposal."
        case .checkoutChanged: return "The Git checkout no longer matches this proposal."
        case .unavailable: return "Rexy could not check this proposal against the project."
        default: return nil
        }
    }

    var nextPending: EditSummary? {
        let pending = items.filter { $0.state == .pending }
        guard let index = pending.firstIndex(where: { $0.id == selected }) else { return pending.first }
        guard pending.count > 1 else { return nil }
        return pending[(index + 1) % pending.count]
    }

    func linkedEdits(for request: Int64) -> [EditSummary] {
        items.filter { sources[$0.id] == request }
    }

    // A follow-up reversal is one recorded group. Redo that group once,
    // even when the original request changed the same file several times.
    func requestUndo(_ request: Int64) -> (target: UndoTarget, edits: [EditSummary], redo: Bool)? {
        let edits = linkedEdits(for: request).filter { $0.state == .applied }
        guard edits.count > 1, let first = edits.first,
              let latest = items.first(where: { $0.state == .applied }) else { return nil }
        let current = reversal(of: first)
        guard latest.id == current.target.id else { return nil }
        if current.target.id == first.id {
            guard edits.allSatisfy({ reversal(of: $0).target.id == $0.id }) else { return nil }
            return (UndoTarget(source: request, edits: edits), edits, false)
        }
        guard edits.allSatisfy({ reversal(of: $0).target.id == latest.id }) else { return nil }
        return (UndoTarget(edit: latest), edits, current.undone)
    }

    func requested(_ id: String, revising parent: EditSummary?) {
        if let parent { setFeedback("", for: parent) }
        access = .review
        section = .edits
        issue = nil
        waiting = id
        showingDraft = false
        responseWithoutEdit = nil
        // Keep the revision's parent visible. An older pending edit must never
        // stand in for the result of a new request.
        if parent == nil || current != parent {
            lookup = UUID()
            loading = false
            selected = nil
            focusLine = nil
            displayed = nil
            diff = nil
        }
    }

    /// Edit states can change even when no new transcript event was recorded.
    func receive(_ page: EventPage, messages: [Event], session: String, on server: Workspace) {
        guard let confirmed = FileAccess(rawValue: page.mode ?? "") else { return }
        if access != confirmed { access = confirmed }
        let latest = page.edits ?? []
        if latest != recent {
            let previous = Set(items.map(\.id))
            let previousLatest = items.first(where: { $0.state == .applied })?.id
            let applied = latest.first { $0.state == .applied && !items.contains($0) }
            replaceRecent(latest)
            if !deciding {
                if applied != nil, let current, current.state == .pending {
                    // A chat edit can invalidate a pending diff in the same file.
                    select(current, session: session, on: server, line: focusLine)
                } else if let applied, selected == previousLatest, previousLatest != nil {
                    select(applied, session: session, on: server)
                } else if let newEdit = latest.first(where: { !previous.contains($0.id) && $0.state == .pending }),
                   waiting != nil || current == nil {
                    // The diff can arrive while the provider is still composing its reply.
                    waiting = nil
                    select(newEdit, session: session, on: server)
                } else if current == nil, waiting == nil, let first = latest.first {
                    select(first, session: session, on: server)
                }
            }
        }
        guard !page.more else { return }
        if let waiting, let source = messages.first(where: { $0.messageId == waiting }),
           let response = messages.first(where: { event in
               guard event.sequence > source.sequence else { return false }
               // A temporary suspension still belongs to the pending proposal.
               if event.kind == "assistant" { return true }
               return event.kind == "suspended" && event.reason != "user_paused" &&
                   event.reason != "provider_retry_scheduled"
           }) {
            self.waiting = nil
            responseWithoutEdit = response
        }
        if let responseWithoutEdit, messages.last?.sequence != responseWithoutEdit.sequence {
            self.responseWithoutEdit = nil
        }
    }

    func link(_ message: Event, session: String, on server: Workspace) async {
        guard !items.isEmpty else { return }
        do {
            let linked = try await server.edits(session, source: message.sequence)
            for edit in linked where items.contains(where: { $0.id == edit.id && $0.digest == edit.digest }) {
                sources[edit.id] = message.sequence
            }
        } catch {
            // Attribution is optional. Do not infer it from the order of arriving proposals.
        }
    }

    func select(_ edit: EditSummary, session: String, on server: Workspace, line: Int? = nil) {
        guard !deciding, items.contains(edit) else { return }
        responseWithoutEdit = nil
        selected = edit.id
        focusLine = line
        displayed = nil
        diff = nil
        issue = nil
        loading = true
        lookup = UUID()
        let token = lookup
        Task { [weak self] in
            do {
                let snapshot = try await server.review(session, edit: edit)
                let parsed = await Task.detached { UnifiedDiff(snapshot.diff) }.value
                guard let self, self.lookup == token else { return }
                self.blocked[edit.id] = edit.state == .pending && snapshot.base != .current ? snapshot.base : nil
                self.displayed = snapshot
                self.diff = parsed
                self.loading = false
            } catch {
                guard let self, self.lookup == token else { return }
                self.issue = error.localizedDescription
                self.loading = false
            }
        }
    }

    func canDecide(_ snapshot: ReviewedEdit, approve: Bool = true) -> Bool {
        (!approve || (access != .readOnly && snapshot.base == .current))
            && !deciding && !loading && issue == nil && snapshot.edit.state == .pending
            && snapshot.edit == current && snapshot == displayed && diff != nil
    }

    func decide(_ snapshot: ReviewedEdit, approve: Bool, on server: Workspace) async {
        guard canDecide(snapshot, approve: approve) else { return }
        deciding = true
        defer { deciding = false }
        do {
            try await server.decide(snapshot, approve: approve)
            let page = try await server.events(snapshot.session, after: 0)
            replaceRecent(page.edits ?? [])
            // Resolving an old pending edit can immediately push it out of the
            // pending-first event window. Confirm that exact edit without replay.
            if current == nil, snapshot.edit.id < Int64.max {
                let history = try await server.editHistory(snapshot.session, before: snapshot.edit.id + 1)
                if let row = history.entries.first, row.edit.id == snapshot.edit.id,
                   row.edit.digest == snapshot.edit.digest, row.edit.state != .pending,
                   row.edit.state != .applying, current == nil {
                    items.append(row.edit)
                    sources[row.edit.id] = row.source
                }
            }
            guard FileAccess(rawValue: page.mode ?? "") != nil, let current, current.digest == snapshot.edit.digest,
                  current.state != .pending, current.state != .applying else {
                throw ClientError("No final edit status returned.")
            }
        } catch {
            // A lost response can follow a successful write. Never replay a decision automatically.
            issue = "Could not confirm the decision. Reload the diff and check its status. \(error.localizedDescription)"
        }
    }
}
