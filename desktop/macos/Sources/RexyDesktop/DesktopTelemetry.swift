import Foundation
import Observation

/// Deliberately closed vocabulary. User text, paths, errors and identifiers
/// have no representation in the desktop performance signal.
enum DesktopOperation: String, Sendable {
    case startup = "desktop.startup"
    case history = "chat.history"
    case replay = "chat.replay"
    case render = "reply.prepare"
    case library = "library.load"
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
    case searchOpen = "search.open"
    case searchClose = "search.close"
    case jump = "chat.jump_latest"
    case restore = "chat.restore_anchor"
    case workspaceOpen = "workspace.open"
    case workspaceClose = "workspace.close_tab"
    case readerClose = "reading.close"
    case terminalStart = "terminal.start"
    case terminalExit = "terminal.exit"
    case attachments = "attachments.index"
    case attachmentScroll = "attachments.scroll"
    case pageSave = "library.page_save"
    case graph = "library.graph"
    case libraryScroll = "library.scroll"
    case media = "reply.preview"
    case pdfPage = "reply.pdf_page"
    case mediaLoad = "reply.load_media"
    case chart = "reply.chart"
    case diagram = "reply.diagram"
    case stall = "ui.main_thread_delay"
}

enum DesktopCount: String, Sendable {
    case blocks, headings, rows, cancelled, reused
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

    static func begin(_ operation: DesktopOperation) -> DesktopSpan? {
        guard let current else { return nil }
        return DesktopSpan(operation, owner: current)
    }

    #if DEBUG
    @Observable final class Delivery {
        var status = "Waiting for a performance trace"
    }
    let delivery = Delivery()
    private let exporter: TraceExporter
    private(set) var pending = [TraceRecord]()
    private var flush: Task<Void, Never>?
    private var probe: Task<Void, Never>?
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
            let interval: UInt64 = 50_000_000
            while !Task.isCancelled {
                let due = DispatchTime.now().uptimeNanoseconds + interval
                do { try await Task.sleep(nanoseconds: interval) } catch { return }
                let now = DispatchTime.now().uptimeNanoseconds
                if now > due + 32_000_000 {
                    self?.record(.init(operation: .stall, duration: now - due))
                }
            }
        }
    }

    // One bounded pending batch and one in flight. A slow or unreachable
    // collector must never block the UI or create an unbounded queue of tasks.
    fileprivate func record(_ record: TraceRecord) {
        guard self === Self.current, pending.count < 128 else { return }
        pending.append(record)
        guard flush == nil else { return }
        flush = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(500)) } catch { return }
                guard let self, !Task.isCancelled else { return }
                let batch = pending
                pending.removeAll(keepingCapacity: true)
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
