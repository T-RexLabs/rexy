import Foundation
import Observation

/// Deliberately closed vocabulary. User text, paths, errors and identifiers
/// have no representation in the desktop performance signal.
enum DesktopOperation: String, Sendable {
    case activity = "chat.activity_expand"
    case message = "chat.message"
    case prepareMessage = "chat.prepare_message"
    case registerMessage = "chat.register_trace"
    case answerAppear = "chat.answer_appear"
    case admission = "harness.admission"
    case inbox = "harness.inbox"
    case route = "harness.route"
    case catalog = "harness.catalog"
    case context = "harness.context"
    case memory = "harness.memory"
    case classify = "harness.classify"
    case persist = "harness.persist"
    case policy = "harness.policy"
    case permission = "harness.permission"
    case retry = "harness.retry_wait"
    case requeue = "harness.requeue"
    case retryDelay = "harness.retry_delay"
    case childWait = "harness.child_wait"
    case child = "harness.child"
    case model = "harness.model"
    case summary = "harness.summary"
    case tool = "harness.tool"
    case read = "harness.parallel_read"
    case program = "harness.program"
    case delivery = "chat.answer_delivery"
    case startup = "desktop.startup"
    case history = "chat.history"
    case replay = "chat.replay"
    case render = "reply.prepare"
    case contextFind = "context.search"
    case contextAdd = "context.add"
    case contextSave = "context.save"
    case library = "library.load"
    case libraryStorage = "library.storage"
    case reading = "reading.open"
    case geometry = "reading.geometry"
    case firstLayout = "reading.first_layout"
    case expand = "reading.expand"
    case split = "reading.restore_split"
    case readerScroll = "reading.scroll"
    case chatScroll = "chat.scroll"
    case sidebarScroll = "sidebar.scroll"
    case projectOpen = "project.open"
    case projectRemove = "project.remove"
    case search = "chat.search"
    case searchCandidates = "chat.search_candidates"
    case searchField = "search.field_focus"
    case firstPreview = "search.first_preview"
    case searchScroll = "search.scroll"
    case searchPreview = "search.preview"
    case savedSearch = "search.artefacts.saved"
    case linkedSearch = "search.artefacts.linked"
    case filterSearch = "search.artefacts.filter"
    case restoreArtefact = "search.artefacts.restore"
    case switchArtefacts = "search.switch_artefacts"
    case switchConversations = "search.switch_conversations"
    case openArtefact = "library.open_artefact"
    case searchOpen = "search.open"
    case searchClose = "search.close"
    case jump = "chat.jump_latest"
    case restore = "chat.restore_anchor"
    case workspaceOpen = "workspace.open"
    case workspaceClose = "workspace.close_tab"
    case readerClose = "reading.close"
    case terminalFind = "terminal.find"
    case browserNote = "browser.reveal_note"
    case terminalStart = "terminal.start"
    case terminalExit = "terminal.exit"
    case attachments = "attachments.index"
    case attachmentScroll = "attachments.scroll"
    case pagePreview = "library.page_preview"
    case pageArrange = "library.page_arrange"
    case pageSave = "library.page_save"
    case graph = "library.graph"
    case editHistoryScroll = "changes.history.scroll"
    case libraryScroll = "library.scroll"
    case media = "reply.preview"
    case pdfPage = "reply.pdf_page"
    case documentText = "reply.document_text"
    case mediaLoad = "reply.load_media"
    case replyReuse = "reply.reuse"
    case tableFilter = "reply.table.filter"
    case tableCompare = "reply.table.compare"
    case chart = "reply.chart"
    case diagram = "reply.diagram"
    case chatPrepare = "chat.prepare"
    case chatActivate = "chat.activate"
    case chatSwitch = "chat.switch"
    case sidebarUpdate = "sidebar.update_history"
    case receive = "chat.apply_events"
    case chatRefresh = "chat.refresh_sessions"
    case switchTab = "workspace.select_tab"
    case fileLoad = "workspace.read_file"
    case highlight = "workspace.highlight"
    case libraryCatalog = "library.catalog_wait"
    case libraryOrigins = "library.origins"
    case libraryIndex = "library.build_index"
    case libraryLinks = "library.discover_links"
    case librarySave = "library.save_copy"
    case contextOpen = "context.open"
    case contextClose = "context.close"
    case contextPreview = "context.preview"
    case contextFilter = "context.filter"
    case contextScan = "context.scan"
    case selectionPrepare = "reply.prepare_selection"
    case selectionEncode = "reply.encode_selection"
    case attachmentImport = "attachments.import"
    case attachmentRead = "attachments.read"
    case attachmentCommit = "attachments.commit"
    case responsiveness = "ui.responsiveness"
    case stall = "ui.main_thread_delay"
}

enum DesktopCount: String, Sendable {
    case blocks, headings, rows, cancelled, reused, failed, step
    case samples, dropped
    case nested, delegated, retries
    case modelCalls = "model_calls"
    case toolCalls = "tool_calls"
    case toolFailures = "tool_failures"
    case nestedCalls = "nested_calls"
    case childCalls = "child_calls"
    case samplesDropped = "samples_dropped"
    case providerKind = "provider_kind"
    case modelFamily = "model_family"
    case toolKind = "tool_kind"
    case inputTokens = "input_tokens"
    case outputTokens = "output_tokens"
    case cachedTokens = "cached_tokens"
    case reasoningTokens = "reasoning_tokens"
    case cacheWriteTokens = "cache_write_tokens"
    case cacheReadReports = "cache_read_reports"
    case inputItems = "input_items"
    case previousItems = "previous_items"
    case matchingItems = "matching_items"
    case sameConfiguration = "same_configuration"
    case contextWindow = "context_window"
    case toolsOffered = "tools_offered"
    case toolsRequested = "tools_requested"
    case argumentBytes = "argument_bytes"
    case resultBytes = "result_bytes"
    case savedBytes = "saved_bytes"
    case contextToolBytes = "context_tool_bytes"
    case truncatedResults = "truncated_results"
    case wireBytes = "wire_bytes"
    case firstEvent = "first_event_ms"
    case firstDelta = "first_delta_ms"
    case rate = "tokens_per_second"
    case retryIndex = "retry_index"
    case batchSize = "batch_size"
    case queue = "queue_ms"
    case dispatch = "dispatch_us"
    case scheduled = "scheduled_ms"
    case requeues
    case gaps16 = "gaps_over_16ms"
    case maxDelay = "max_delay_us"
    case delayed = "delays_over_16ms"
    case displayTicks = "display_ticks"
    case longGaps = "gaps_over_33ms"
    case firstTick = "first_tick_us"
    case peakGap = "max_gap_us"
}

@MainActor
final class DesktopSpan {
    private let operation: DesktopOperation
    private let trace: UUID
    private let id = UUID()
    private let parent: UUID?
    private let start = DispatchTime.now().uptimeNanoseconds
    private weak var owner: DesktopTelemetry?

    fileprivate init(_ operation: DesktopOperation, owner: DesktopTelemetry, parent: DesktopSpan? = nil) {
        self.owner = owner
        self.operation = operation
        trace = parent?.trace ?? UUID()
        self.parent = parent?.id
    }

    func child(_ operation: DesktopOperation) -> DesktopSpan? {
        guard let owner else { return nil }
        return DesktopSpan(operation, owner: owner, parent: self)
    }

    #if DEBUG
    private var totals = MessageTotals()
    private var step = 0
    private var lastCallEnd: UInt64 = 0

    func delivered(at received: UInt64, recordedAt: Int64) {
        guard recordedAt > 0, UInt64(recordedAt) <= received / 1_000_000 else { return }
        // Persisted events have millisecond resolution. Keep delivery after the last call.
        let start = max(lastCallEnd, UInt64(recordedAt) * 1_000_000)
        if start <= received { interval(.delivery, end: received, duration: received - start) }
    }

    func finishMessage(received: UInt64, failed: Bool, cancelled: Bool) {
        guard let owner else { return }
        self.owner = nil
        let now = UInt64(Date().timeIntervalSince1970 * 1_000_000_000)
        let total = DispatchTime.now().uptimeNanoseconds - start
        let delay = now > received ? now - received : 0
        owner.record(.init(operation: operation, trace: trace, id: id,
                           duration: total - min(total, delay),
                           counts: totals.finished(failed: failed, cancelled: cancelled), end: received))
    }

    func interval(_ operation: DesktopOperation, end: UInt64, duration: UInt64, failed: Bool = false,
                  counts: [DesktopCount: Int] = [:]) {
        guard let owner, duration <= end else { return }
        lastCallEnd = max(lastCallEnd, end)
        step += 1
        totals.include(operation, counts: counts, failed: failed)
        var attributes = counts
        attributes[.failed] = failed ? 1 : 0
        attributes[.step] = step
        owner.record(.init(operation: operation, trace: trace, parent: id, duration: duration,
                           counts: attributes, end: end))
    }
    #endif

    /// An early exit is cancellation unless the caller observed an error.
    /// No error descriptions or dynamic attributes cross this boundary.
    func finish(cancelled: Bool = Task.isCancelled, failed: Bool = false, rows: Int? = nil) {
        var counts: [DesktopCount: Int] = [.cancelled: cancelled ? 1 : 0, .failed: failed && !cancelled ? 1 : 0]
        counts[.rows] = rows
        end(counts)
    }

    func end(_ counts: [DesktopCount: Int] = [:]) {
        guard let owner else { return }
        self.owner = nil
        #if DEBUG
        owner.record(.init(operation: operation, trace: trace, id: id, parent: parent,
                           duration: DispatchTime.now().uptimeNanoseconds - start, counts: counts))
        #endif
    }
}

@MainActor
final class DesktopTelemetry {
    static private(set) var current: DesktopTelemetry?

    // Include the main queue delay after a UI action. This measures the
    // next opportunity to handle input, not a frame presentation time.
    static func interaction(_ operation: DesktopOperation) {
        guard let span = begin(operation) else { return }
        DispatchQueue.main.async { span.end() }
    }

    static func begin(_ operation: DesktopOperation, parent: DesktopSpan? = nil) -> DesktopSpan? {
        if let parent { return parent.child(operation) }
        guard let current else { return nil }
        return DesktopSpan(operation, owner: current)
    }

    #if DEBUG
    @Observable final class Delivery {
        var status = "Waiting for a performance trace"
    }
    let delivery = Delivery()
    let messages = MessageTraces()
    private let exporter: TraceExporter
    private(set) var pending = [TraceRecord]()
    private var flush: Task<Void, Never>?
    private var probe: Task<Void, Never>?
    private var dropped = 0
    private var gesture: ScrollMeasurement?

    func scrolling(_ operation: DesktopOperation, active: Bool) {
        if active {
            guard gesture?.operation != operation else { return }
            gesture?.finish()
            gesture = ScrollMeasurement(operation)
        } else if gesture?.operation == operation {
            gesture?.finish()
            gesture = nil
        }
    }

    private init(endpoint: URL) {
        exporter = TraceExporter(endpoint: endpoint)
    }

    static func configure(_ configuration: TraceConfiguration) {
        stop()
        guard configuration.enabled, let endpoint = configuration.endpoint else { return }
        current = DesktopTelemetry(endpoint: endpoint)
    }

    static func stop() {
        current?.messages.stop()
        current?.monitor(false)
        current?.flush?.cancel()
        current?.pending.removeAll()
        current?.exporter.cancel()
        current = nil
    }

    // Only measure scheduling delay in the foreground. Uptime excludes sleep.
    func monitor(_ active: Bool) {
        probe?.cancel()
        probe = nil
        guard active else {
            gesture?.finish()
            gesture = nil
            return
        }
        probe = Task { [weak self] in
            var window = SchedulingWindow()
            let interval: UInt64 = 50_000_000
            while !Task.isCancelled {
                let due = DispatchTime.now().uptimeNanoseconds + interval
                do { try await Task.sleep(nanoseconds: interval) } catch { return }
                let now = DispatchTime.now().uptimeNanoseconds
                guard !Task.isCancelled, let self else { return }
                let delay = now > due ? now - due : 0
                if let sample = window.add(delay: delay, now: now) {
                    record(sample)
                }
                if now > due + 32_000_000 {
                    record(.init(operation: .stall, duration: now - due))
                }
            }
        }
    }

    // Report buffer pressure on an existing record, without using another slot.
    func takeBatch() -> [TraceRecord] {
        guard !pending.isEmpty else { return [] }
        if dropped > 0 {
            pending[0].counts[.dropped] = dropped
            dropped = 0
        }
        let batch = pending
        pending.removeAll(keepingCapacity: true)
        return batch
    }

    // One bounded pending batch and one in flight. A slow or unreachable
    // collector must never block the UI or create an unbounded queue of tasks.
    fileprivate func record(_ record: TraceRecord) {
        guard self === Self.current else { return }
        if pending.count >= 128 {
            dropped += 1
            guard record.operation == .message,
                  let index = pending.lastIndex(where: { $0.operation != .message }) else { return }
            pending.remove(at: index)
        }
        pending.append(record)
        guard flush == nil else { return }
        flush = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(500)) } catch { return }
                guard let self, !Task.isCancelled else { return }
                let batch = takeBatch()
                let status = await exporter.send(batch)
                guard !Task.isCancelled else { return }
                if let status {
                    delivery.status = "Last export returned HTTP \(status)"
                } else {
                    delivery.status = "Couldn’t reach the collector"
                }
                if pending.isEmpty {
                    flush = nil
                    return
                }
            }
        }
    }
    #endif
}
