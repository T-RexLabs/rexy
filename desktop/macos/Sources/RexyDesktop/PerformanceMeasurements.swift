import SwiftUI

#if DEBUG

/// Pool the existing foreground probe samples. No extra timer or per-tick export.
/// The interval is elapsed uptime, so delayed wakeups do not shorten the window.
struct SchedulingWindow {
    private var start: UInt64
    private var samples = 0
    private var delayed = 0
    private var peak: UInt64 = 0

    init(start: UInt64 = DispatchTime.now().uptimeNanoseconds) {
        self.start = start
    }

    mutating func add(delay: UInt64, now: UInt64) -> TraceRecord? {
        samples += 1
        if delay > 16_000_000 { delayed += 1 }
        peak = max(peak, delay)
        guard now - start >= 5_000_000_000 else { return nil }
        defer { self = SchedulingWindow(start: now) }
        return TraceRecord(operation: .responsiveness, duration: now - start,
                           counts: [.samples: samples, .delayed: delayed, .maxDelay: Int(peak / 1_000)])
    }
}

/// Record the requested passage and the entire layout separately. Blocks
/// can arrive out of order or reuse heights without creating their views.
@MainActor
final class ReadingMeasurement {
    private let load: DesktopSpan
    private let first: DesktopSpan?
    private let geometry: DesktopSpan?
    private let target: Int
    private var measured = IndexSet()
    private var rendered = IndexSet()
    private var reused = IndexSet()

    init?(target: Int? = nil) {
        guard let span = DesktopTelemetry.begin(.reading) else { return nil }
        load = span
        first = span.child(.firstLayout)
        geometry = span.child(.geometry)
        self.target = target ?? 0
    }

    func laidOut(_ range: Range<Int>, total: Int, cached: Bool = false) {
        guard rendered.count < total else { return }
        if cached {
            reused.insert(integersIn: range)
        } else {
            rendered.insert(integersIn: range)
            if range.contains(target) { first?.end([.blocks: range.count]) }
        }
        measured.insert(integersIn: range)
        if measured.count == total { geometry?.end([.blocks: total, .reused: reused.count]) }
        if rendered.count == total { load.end([.blocks: total, .cancelled: 0]) }
    }

    func interrupt() {
        first?.end([.cancelled: 1])
        geometry?.end([.cancelled: 1])
        load.end([.cancelled: 1])
    }
}

/// One display link per active scroll gesture. Callback gaps measure main-loop
/// delivery on the window's display, not frames presented by the compositor.
@MainActor
final class ScrollMeasurement: NSObject {
    let operation: DesktopOperation
    private let span: DesktopSpan
    private var link: CADisplayLink?
    private var previous = DispatchTime.now().uptimeNanoseconds
    private var ticks = 0
    private var gaps16 = 0
    private var longGaps = 0
    private var firstTick = 0
    private var peak: UInt64 = 0

    init?(_ operation: DesktopOperation) {
        // macOS also delivers wheel gestures to visible, non-key windows.
        guard let window = NSApp.mainWindow ?? NSApp.windows.first(where: { $0.isVisible && $0.canBecomeMain }),
              let span = DesktopTelemetry.begin(operation) else { return nil }
        self.operation = operation
        self.span = span
        super.init()
        link = window.displayLink(target: self, selector: #selector(tick))
        link?.add(to: .main, forMode: .common)
    }

    @objc private func tick() {
        ticks += 1
        sample()
        if ticks == 1 { firstTick = Int(peak / 1_000) }
    }

    private func sample() {
        let now = DispatchTime.now().uptimeNanoseconds
        let gap = now - previous
        previous = now
        peak = max(peak, gap)
        if gap > 16_000_000 { gaps16 += 1 }
        if gap > 33_000_000 { longGaps += 1 }
    }

    func finish() {
        link?.invalidate()
        link = nil
        sample()
        span.end([.displayTicks: ticks, .firstTick: firstTick, .peakGap: Int(peak / 1_000), .gaps16: gaps16, .longGaps: longGaps])
    }
}
#endif

extension View {
    @ViewBuilder
    func measureScrolling(_ operation: DesktopOperation) -> some View {
        #if DEBUG
        if #available(macOS 15, *) {
            onScrollPhaseChange { _, phase in
                DesktopTelemetry.current?.scrolling(operation, active: phase == .interacting || phase == .decelerating)
            }
            .onDisappear { DesktopTelemetry.current?.scrolling(operation, active: false) }
        } else {
            self
        }
        #else
        self
        #endif
    }
}
