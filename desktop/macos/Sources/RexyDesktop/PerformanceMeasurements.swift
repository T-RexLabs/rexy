import SwiftUI

#if DEBUG

/// A reader is ready in stages. Measure delivery of geometry for the content,
/// not just the synchronous call that selects a tab.
@MainActor
final class ReadingMeasurement {
    private let load: DesktopSpan
    private var first: DesktopSpan?
    private var batch: DesktopSpan?

    init?() {
        guard let span = DesktopTelemetry.begin(.reading) else { return nil }
        load = span
        first = span.child(.firstLayout)
    }

    func appending() {
        if batch == nil { batch = load.child(.batch) }
    }

    func laidOut(visible: Int, total: Int) {
        first?.end([.blocks: visible])
        first = nil
        batch?.end([.blocks: visible])
        batch = nil
        if visible == total { load.end([.blocks: total, .cancelled: 0]) }
    }

    func interrupt() {
        first?.end([.cancelled: 1])
        batch?.end([.cancelled: 1])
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
    private var longGaps = 0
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
    }

    private func sample() {
        let now = DispatchTime.now().uptimeNanoseconds
        let gap = now - previous
        previous = now
        peak = max(peak, gap)
        if gap > 33_000_000 { longGaps += 1 }
    }

    func finish() {
        link?.invalidate()
        link = nil
        sample()
        span.end([.displayTicks: ticks, .peakGap: Int(peak / 1_000), .longGaps: longGaps])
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
