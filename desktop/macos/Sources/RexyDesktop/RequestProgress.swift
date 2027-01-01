import RexyClient
import SwiftUI

/// A snapshot of observable work, separate from the durable transcript.
struct RequestProgress: Equatable {
    let title: String
    let target: String?
    let started: Date?
    private let waitingForModel: Bool

    init(_ title: String) {
        self.title = title
        target = nil
        started = nil
        waitingForModel = false
    }

    init?(page: EventPage, transcript: Transcript) {
        guard let title = page.progress,
              page.activity?.work != nil || transcript.providerFailure == nil else { return nil }
        self.title = title
        waitingForModel = page.activity?.work?.step == "waiting_for_model" && page.draft == nil &&
            page.activity?.summarizing != true
        target = page.activity?.work.flatMap(transcript.activeToolLabel)
        if let ms = page.activity?.workStartedAtMs, ms > 0, page.activity?.work != nil {
            started = Date(timeIntervalSince1970: Double(ms) / 1000)
        } else {
            started = nil
        }
    }

    func label(provider: String?) -> String {
        if waitingForModel, let provider { return "Waiting for " + provider }
        return target ?? title
    }
}

/// Keep timer invalidation local. Scrolling and token delivery must not reset it.
private struct TurnElapsed: View {
    let start: Date

    var body: some View {
        TimelineView(.periodic(from: .now, by: 1)) { context in
            let seconds = max(0, Int(context.date.timeIntervalSince(start)))
            Text(seconds < 60 ? "\(seconds)s" : "\(seconds / 60)m \(seconds % 60)s")
                .monospacedDigit()
                .accessibilityLabel("Elapsed time")
                .accessibilityValue("\(seconds) seconds")
        }
        .fixedSize()
        .help("Elapsed time since this turn started")
    }
}

struct ProgressLabel: View {
    let progress: RequestProgress
    @EnvironmentObject private var model: DesktopModel

    var body: some View {
        let label = model.steering ? "Steering…" : model.stopping ? "Pausing…" :
            model.tabs.appWindow.control?.status ?? progress.label(provider: model.provider?.name)
        HStack(spacing: FlightDeck.Spacing.small) {
            ProgressView().controlSize(.small).accessibilityHidden(true)
            Text(verbatim: label).lineLimit(1).truncationMode(.middle).help(label)
            if let start = progress.started {
                TurnElapsed(start: start).font(FlightDeck.TypeScale.caption)
            }
        }
        .font(FlightDeck.TypeScale.secondary)
        .foregroundStyle(FlightDeck.muted)
    }
}

/// Keep live work visible while the user reads an older reply. Leave completed
/// actions with the message they belong to, including after pause and replay.
struct RequestActivity: View {
    @EnvironmentObject private var model: DesktopModel

    var body: some View {
        if let progress = model.progress, !model.disconnected, !model.paused {
            HStack(spacing: FlightDeck.Spacing.small) {
                if let request = model.tabs.appWindow.control, let plan = request.proposal {
                    if !request.running {
                        Label("Review in App Window", systemImage: "macwindow")
                    } else {
                        Text(request.status)
                        if plan.steps.count > 1 {
                            if request.paused {
                                Button("Resume") { model.tabs.appWindow.approveControls() }
                                    .disabled(request.inFlight)
                            } else {
                                Button("Pause") { model.tabs.appWindow.pauseControl() }
                            }
                        }
                    }
                    Button("Stop") { model.tabs.appWindow.resume() }
                } else {
                    ProgressLabel(progress: progress)
                }
                Spacer(minLength: 0)
            }
            .font(FlightDeck.TypeScale.secondary)
            .foregroundStyle(FlightDeck.muted)
            .padding(.horizontal, FlightDeck.Spacing.transcript)
            .frame(maxWidth: 820, minHeight: FlightDeck.Control.row)
        } else {
            RequestRecovery()
        }
    }
}
