import RexyClient
import SwiftUI

// Only navigation state survives a visit. Recompute matches against the
// current project, connection and draft instead of retaining history text.
@MainActor @Observable
final class SearchLocation {
    enum Order: String, CaseIterable {
        case recent = "Newest first"
        case oldest = "Oldest first"
        case title = "Title"

        func arrange(_ rows: [ConversationResult]) -> [ConversationResult] {
            switch self {
            case .recent: return rows
            case .oldest: return rows.sorted { ($0.activity ?? .distantFuture) < ($1.activity ?? .distantFuture) }
            case .title: return rows.sorted { $0.title.localizedStandardCompare($1.title) == .orderedAscending }
            }
        }
    }

    var artefacts = false {
        didSet { if !artefacts { discardSavedRead() } }
    }
    var linkRevision = UUID()
    @ObservationIgnored private var savedRead: ArtefactSearch.SavedRead?

    func prepareSavedRead(_ model: DesktopModel) {
        discardSavedRead()
        savedRead = ArtefactSearch.SavedRead(model)
    }

    private func discardSavedRead() {
        savedRead?.cancel()
        savedRead = nil
    }

    func takeSavedRead(connection: String, revision: UUID) -> ArtefactSearch.SavedRead? {
        guard savedRead?.connection == connection, savedRead?.revision == revision else {
            discardSavedRead()
            return nil
        }
        defer { savedRead = nil }
        return savedRead
    }

    var artefactFilters = ArtefactFilters()
    var selectedItem: String? {
        didSet { if oldValue != selectedItem { cancelRestore() } }
    }
    var query = ""
    var filters = ConversationFilters()
    var order = Order.recent
    var selection: SidebarChat?
    var focusRequest = UUID()

    private var lastArchive: Bool?
    @ObservationIgnored private var fieldSpan: DesktopSpan?
    @ObservationIgnored private var previewSpan: DesktopSpan?
    @ObservationIgnored private var restoreSpan: DesktopSpan?

    func beginOpening(inProject: Bool = false) {
        fieldSpan = DesktopTelemetry.begin(.searchField)
        if artefacts && !inProject {
            if selectedItem != nil { restoreSpan = DesktopTelemetry.begin(.restoreArtefact) }
        } else {
            previewSpan = DesktopTelemetry.begin(.firstPreview)
        }
    }

    func restoredArtefact(_ id: String) {
        guard id == selectedItem, let span = restoreSpan else { return }
        restoreSpan = nil
        DispatchQueue.main.async { span.end([.cancelled: 0]) }
    }

    func cancelRestore() {
        restoreSpan?.end([.cancelled: 1])
        restoreSpan = nil
    }

    func fieldFocused() {
        fieldSpan?.end()
        fieldSpan = nil
    }

    func previewLoaded() {
        previewSpan?.end()
        previewSpan = nil
    }

    func finishVisit() {
        discardSavedRead()
        cancelRestore()
        fieldSpan?.end([.cancelled: 1])
        previewSpan?.end([.cancelled: 1])
        fieldSpan = nil
        previewSpan = nil
    }

    func followSidebar(archive: Bool) {
        if archive != lastArchive {
            filters.archive = archive
            lastArchive = archive
        }
    }

    func focus(project: URL?, available: [URL]) {
        // Project history is keyed by path. A folder URL from a picker can
        // have a different base URL or trailing slash than its sidebar entry.
        if let selected = artefactFilters.project, !available.contains(where: { $0.path == selected.path }) {
            artefactFilters.project = nil
        }
        if let project {
            artefacts = false
            let folder = Workspace.projectRoot(project)
            filters.project = available.first { $0.path == project.path || $0.path == folder.path } ?? folder
        } else if let last = filters.project, !available.contains(where: { $0.path == last.path }) {
            filters.project = nil
        }
        focusRequest = UUID()
    }
}

enum SearchExcerpt {
    static func draft(_ draft: ComposerDraft, title: String) -> String? {
        for text in [draft.text] + draft.annotations.map(\.note) {
            let sample = text.prefix(240).split(whereSeparator: \.isWhitespace).joined(separator: " ")
            if !sample.isEmpty, sample != title { return sample }
        }
        return nil
    }
}

// Lazy rows can arrive together. Admit a single read at a time, and skip
// rows that scrolled away or changed scope while waiting for their turn.
@MainActor
final class SearchPreviews {
    private var reading = false
    private var waiting: [CheckedContinuation<Void, Never>] = []

    func load(_ result: ConversationResult, model: DesktopModel, first: Bool) async throws -> String? {
        // The first row is already waiting for focus. Debounce only rows
        // that are likely to disappear during scrolling.
        if !first { try await Task.sleep(for: .milliseconds(45)) }
        if reading { await withCheckedContinuation { waiting.append($0) } }
        reading = true
        defer {
            if waiting.isEmpty { reading = false }
            else { waiting.removeFirst().resume() }
        }
        try Task.checkCancellation()
        let chat = result.id
        guard let item = model.projects[chat.url.path], item.connectionKey == chat.connection,
              !item.hidden.contains(chat.id), !item.isIncoming(chat.id),
              item.relocated?.contains(chat.id) != true else { return nil }
        let span = DesktopTelemetry.begin(.searchPreview)
        defer { span?.end([.cancelled: Task.isCancelled ? 1 : 0]) }
        let events: [Event]
        if chat.url == model.root, chat.connection == model.connectionKey,
           let workspace = model.workspace, !model.disconnected {
            let page = try await workspace.events(chat.id, after: 0)
            guard FileAccess(rawValue: page.mode ?? "") != nil else { return nil }
            events = page.events
        } else {
            let page = try await StoredMessages.read(binary: model.serverURL(), sessions: model.sessionsDirectory(),
                                                     project: chat.url, connection: chat.connection, id: chat.id, after: 0)
            events = page.events
        }
        try Task.checkCancellation()
        return ConversationMatch.preview(in: events, offline: chat.connection == "offline", title: result.title)
    }
}
