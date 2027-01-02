import RexyClient
import SwiftUI

/// The same interruption and primary action in chat and expanded Changes.
/// Reconnecting restores access. Only Resume or Retry starts work.
enum RequestInterruption: Equatable {
    case offline(String)
    case paused
    case failed(String, signIn: Bool)

    var title: String {
        switch self {
        case .offline(let title), .failed(let title, _): title
        case .paused: "Paused"
        }
    }

    var symbol: String {
        switch self {
        case .offline: "bolt.slash"
        case .paused: "pause.circle"
        case .failed: "exclamationmark.triangle"
        }
    }

    func hint(draft: Bool) -> String {
        switch self {
        case .offline: "Reconnect to check the conversation. Your draft stays on this Mac."
        case .paused: draft ? "Resume keeps your draft. Steer sends it and resumes." :
            "Resume or type a correction to steer this request."
        case .failed(_, true): draft ? "Restore access, then retry. Your draft stays unsent." :
            "Restore access, then retry the previous request."
        case .failed(_, false): draft ? "Retry keeps your draft unsent." : "Retry the previous request."
        }
    }
}

extension DesktopModel {
    var interruption: RequestInterruption? {
        if disconnected {
            return .offline(historyRecovery.map { Provider.label($0.slot) + " unavailable" } ?? "Disconnected")
        }
        if let failure = providerFailure { return .failed(failure.interruption, signIn: failure.needsProviderSignIn) }
        return paused ? .paused : nil
    }
}

private struct RecoveryActions: View {
    let interruption: RequestInterruption
    @EnvironmentObject private var model: DesktopModel

    var body: some View {
        Group {
            switch interruption {
            case .offline:
                Button(model.historyRecovery == nil ? "Reconnect" : "Reconnect…") { model.runCommand(.reconnect) }
                    .help("Restore the connection without resending the request")
            case .paused:
                Button("Resume") { model.runCommand(.resume) }
                    .help("Resume without sending the draft")
            case .failed(_, let signIn):
                if signIn {
                    Button(model.activeConnection == nil ? "Reload configuration" : "Connect provider…") {
                        model.repairProvider()
                    }
                }
                Button("Retry") { model.runCommand(.retry) }
                    .help("Retry the previous request without sending the draft")
            }
        }
        .fixedSize()
        .disabled(model.busy)
    }
}

struct RequestControls: View {
    @EnvironmentObject private var model: DesktopModel

    var body: some View {
        if model.interruption != nil || model.generating || model.steering {
            HStack(spacing: FlightDeck.Spacing.row) {
                if model.steering && !model.disconnected {
                    Text("Steering…")
                } else if let interruption = model.interruption {
                    Label(interruption.title, systemImage: interruption.symbol)
                    RecoveryActions(interruption: interruption)
                } else if let progress = model.progress {
                    ProgressLabel(progress: progress)
                    if !model.stopping {
                        Button("Pause") { model.runCommand(.pause) }
                            .accessibilityLabel("Pause request")
                    }
                }
                Button("Show chat") { model.revealConversation() }
            }
            .disabled(model.busy)
            .lineLimit(1)
            .font(FlightDeck.TypeScale.secondary)
            .foregroundStyle(FlightDeck.muted)
        }
    }
}

struct RequestRecovery: View {
    @EnvironmentObject private var model: DesktopModel

    var body: some View {
        if model.steering && !model.disconnected {
            Label("Steering…", systemImage: "arrow.turn.down.right")
                .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
        } else if let interruption = model.interruption {
            VStack(alignment: .leading, spacing: FlightDeck.Spacing.small) {
                ViewThatFits(in: .horizontal) {
                    HStack {
                        heading(interruption).fixedSize()
                        Spacer(minLength: FlightDeck.Spacing.small)
                        RecoveryActions(interruption: interruption)
                    }
                    VStack(alignment: .leading, spacing: FlightDeck.Spacing.small) {
                        heading(interruption)
                        HStack { RecoveryActions(interruption: interruption) }
                    }
                }
                Text(interruption.hint(draft: !model.draft.isEmpty || !model.annotations.isEmpty))
                    .foregroundStyle(FlightDeck.muted)
                    .fixedSize(horizontal: false, vertical: true)
                if let request = model.transcript.messages.last(where: { $0.kind == "user" }),
                   let applied = model.review.linkedEdits(for: request.sequence).first(where: { $0.state == .applied }) {
                    Button("View applied changes") { model.showEdits(applied) }
                }
                if let detail = model.historyRecovery?.reason ?? model.connectionIssue ?? model.providerFailure?.detail,
                   !detail.isEmpty {
                    DisclosureGroup("Details") {
                        // Size the viewport to the error, up to five lines.
                        let text = Text(verbatim: detail)
                        text.lineLimit(5).fixedSize(horizontal: false, vertical: true)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .hidden()
                            .overlay {
                                ScrollView {
                                    text.textSelection(.enabled)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                }
                                .scrollBounceBehavior(.basedOnSize)
                            }
                    }
                    .disclosureGroupStyle(SectionDisclosureStyle())
                    .foregroundStyle(FlightDeck.muted)
                    .id(detail)
                }
            }
            .font(FlightDeck.TypeScale.secondary)
            .foregroundStyle(FlightDeck.text)
            .padding(FlightDeck.Spacing.row)
            .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            .padding(.horizontal, FlightDeck.Spacing.panel)
            .frame(maxWidth: 820)
        }
    }

    private func heading(_ interruption: RequestInterruption) -> some View {
        Label(interruption.title, systemImage: interruption.symbol)
            .font(FlightDeck.TypeScale.label)
            .foregroundStyle(interruption == .paused ? FlightDeck.text : FlightDeck.warning)
    }
}
