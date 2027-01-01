import RexyClient
import SwiftUI

extension EventPage {
    var generatingReply: Bool {
        guard !more, paused != true, activity?.summarizing != true else { return false }
        let step = activity?.work?.step
        if step == "tool" { return false }
        return draft != nil || step == "writing_reply" || step == "waiting_for_model"
    }

    // A provider can finish between any two polls. Bound the wait during
    // generation without polling idle or paused conversations more often.
    func nextPoll(afterAdmission elapsed: Duration) -> Duration {
        if paused == true { return .milliseconds(500) }
        if elapsed < .milliseconds(90) { return .milliseconds(90) }
        if generatingReply { return .milliseconds(125) }
        if elapsed < .milliseconds(290) { return .milliseconds(210) }
        return .milliseconds(500)
    }

    var progress: String? {
        guard !more, paused != true else { return nil }
        if activity?.summarizing == true { return "Summarizing conversation" }
        if draft != nil { return "Writing reply" }
        guard let work = activity?.work else {
            return (conversation?.waiting ?? 0) > 0 ? "Waiting to start" : nil
        }
        switch work.step {
        case "waiting_for_model": return "Waiting for a response"
        case "writing_reply": return "Writing reply"
        case "tool":
            switch work.name {
            case "desktop.window_steps": return "Reviewing App Window steps"
            case "desktop.set_checkbox": return "Checking the selected checkbox"
            case "tools.execute": return "Analyzing in Code Mode"
            case "library.query": return "Checking Library pages"
            case "web.search": return "Searching the web"
            case "web.fetch": return "Reading a web page"
            case "workspace.read": return "Reading a file"
            case "workspace.search": return "Searching the project"
            case "workspace.list": return "Listing files"
            case "workspace.edit", "workspace.apply_patch", "workspace.replace": return "Preparing changes"
            default: return "Using a tool"
            }
        default: return "Preparing a response"
        }
    }
}

enum SteeringCheckpoint {
    case waiting, ready, changed

    static func check(_ transcript: Transcript, after cursor: Int64, paused: Bool) -> Self {
        // Never resume a newer turn or retry a provider failure as a correction.
        let recent = transcript.messages.reversed().prefix { $0.sequence > cursor }
        if recent.contains(where: { $0.kind == "user" || $0.kind == "assistant" }) { return .changed }
        guard let last = recent.first, last.kind == "suspended" else { return .waiting }
        guard last.reason == "user_paused" else { return .changed }
        return paused ? .ready : .waiting
    }
}

extension Event {
    var interruption: String {
        if needsProviderSignIn { return "Check your provider sign-in" }
        switch reason {
        case "user_paused": return "Request paused"
        case "provider_retry_scheduled": return "Waiting to retry"
        case "provider_deadline": return "The provider took too long to respond"
        case "provider_unavailable": return "The provider is unavailable"
        case "provider_rate_limit", "provider_rate_limited": return "Provider rate limit reached"
        default: return isProviderFailure ? "The provider could not finish this request" : "Request interrupted"
        }
    }

    var superseded: Bool {
        outcome == "failed" && toolSummary == "Skipped after your correction"
    }

    var isWindowAction: Bool { name == "desktop.set_checkbox" || name == "desktop.window_steps" }

    var operationTitle: String {
        if name == "workspace.list", toolLabel == "List ." { return "List project files" }
        if editDiffId != nil, let label = toolLabel, label.hasPrefix("Propose edit to ") {
            return "Edited " + label.dropFirst("Propose edit to ".count)
        }
        if name == "tools.execute", !superseded { return "Code Mode" }
        if let toolLabel, !toolLabel.isEmpty { return toolLabel }
        switch name {
        case "desktop.window_steps":
            if outcome == "succeeded" { return "Verified App Window changes" }
            if let summary = toolSummary, summary.hasPrefix("target changed after ") || summary.hasPrefix("stopped after ") {
                return summary.prefix(1).uppercased() + summary.dropFirst()
            }
            switch toolSummary {
            case "window cancelled": return "App Window request cancelled"
            case "window target changed": return "Target changed before the step ran"
            default: return outcome == "failed" ? "App Window request stopped" : "Check the original window"
            }
        case "desktop.set_checkbox":
            if outcome == "succeeded" { return "Verified checkbox state" }
            if toolSummary == "checkbox cancelled" { return "Checkbox request cancelled" }
            if toolSummary == "checkbox target changed" { return "Checkbox changed before approval" }
            return outcome == "failed" ? "Checkbox request stopped" : "Checkbox state unconfirmed"
        case "web.search": return "Searched the web"
        case "web.fetch": return "Read web page"
        case "workspace.read": return "Read file"
        case "workspace.search": return "Search project"
        case "workspace.list": return "List files"
        case "workspace.edit", "workspace.replace", "workspace.apply_patch": return "File changes"
        default: return name ?? "Tool"
        }
    }
}

struct ActivityRow: View {
    let events: [Event]

    static func summary(_ events: [Event]) -> String {
        if events.count == 1, events[0].isWindowAction { return events[0].operationTitle }
        let skipped = events.filter(\.superseded).count
        if skipped > 0 && skipped == events.count { return "Skipped after your correction" }
        let failures = events.filter { $0.outcome == "failed" }.count - skipped
        let uncertain = events.filter { $0.outcome != "succeeded" && $0.outcome != "failed" }.count
        if events.count == 1, events[0].name == "tools.execute" {
            if failures > 0 { return "Code Mode failed" }
            if uncertain > 0 { return "Code Mode · outcome unconfirmed" }
        }
        if failures > 0 || uncertain > 0 || skipped > 0 {
            var results = [events.count == 1 ? "1 action" : "\(events.count) actions"]
            if skipped > 0 { results.append("\(skipped) skipped") }
            if failures > 0 { results.append("\(failures) failed") }
            if uncertain > 0 { results.append("\(uncertain) unconfirmed") }
            return results.joined(separator: " · ")
        }
        let programs = events.filter { $0.name == "tools.execute" }
        if !programs.isEmpty {
            let reads = events.filter { $0.name != "tools.execute" }
            if reads.isEmpty {
                if programs.count == 1, let summary = programs[0].toolSummary, summary != "0 reads" {
                    return "Code Mode · " + summary
                }
                return programs.count == 1 ? "Code Mode" : "Code Mode · \(programs.count) runs"
            }
            if reads.allSatisfy({ $0.name == "workspace.read" }) {
                let checks = reads.filter { $0.toolSummary == "Checked file version" }.count
                if checks == reads.count, programs.count == 1, programs[0].toolSummary == "Reused verified result" {
                    return "Reused verified result"
                }
                if checks > 0 {
                    let versions = checks == 1 ? "1 version check" : "\(checks) version checks"
                    let scans = reads.count - checks
                    if scans == 0 { return versions }
                    return versions + (scans == 1 ? " · 1 file read" : " · \(scans) file reads")
                }
                let targets = Set(reads.compactMap(\.toolLabel))
                if targets.count == reads.count {
                    return reads.count == 1 ? "Analyzed 1 file" : "Analyzed \(reads.count) files"
                }
                return reads.count == 1 ? "Code Mode · 1 file read" : "Code Mode · \(reads.count) file reads"
            }
            if reads.allSatisfy({ $0.name == "library.query" }) {
                return reads.count == 1 ? "Code Mode · 1 Library query" : "Code Mode · \(reads.count) Library queries"
            }
            if reads.allSatisfy({ $0.name == "web.search" || $0.name == "web.fetch" }) {
                return reads.count == 1 ? "Code Mode · 1 web lookup" : "Code Mode · \(reads.count) web lookups"
            }
        }
        if events.count == 1 { return events[0].operationTitle }
        if events.allSatisfy({ $0.name == "workspace.read" }) {
            let targets = Set(events.compactMap(\.toolLabel))
            if targets.count == events.count { return "Read \(targets.count) files" }
            return "\(events.count) file reads"
        }
        return "\(events.count) actions"
    }

    var body: some View {
        if events.count == 1, let event = events.first, event.isWindowAction {
            Label(event.operationTitle, systemImage: event.outcome == "succeeded" ? "checkmark.square" : "macwindow")
                .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
        } else {
            details
        }
    }

    private var details: some View {
        DisclosureGroup {
            VStack(alignment: .leading, spacing: FlightDeck.Spacing.small) {
                ForEach(events) { event in
                    let success = event.outcome == "succeeded"
                    let warning = !success && !event.superseded
                    HStack(alignment: .firstTextBaseline, spacing: FlightDeck.Spacing.small) {
                        Image(systemName: warning ? "exclamationmark.triangle" : success ? "checkmark" : "arrow.turn.down.right")
                            .foregroundStyle(warning ? FlightDeck.warning : FlightDeck.muted)
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(verbatim: event.operationTitle)
                            if warning {
                                Text(event.outcome == "failed" ? "Failed" : "Outcome unconfirmed")
                                    .foregroundStyle(FlightDeck.warning)
                            }
                            if let summary = event.toolSummary { Text(verbatim: summary) }
                        }
                    }
                    .accessibilityElement(children: .combine)
                }
            }
            .padding(.vertical, FlightDeck.Spacing.compact)
            .frame(maxWidth: .infinity, alignment: .leading)
        } label: {
            Label(Self.summary(events), systemImage: "checklist").lineLimit(2)
        }
        .disclosureGroupStyle(SectionDisclosureStyle())
        .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
    }
}

/// Expanded Changes has no composer. Keep recovery available even when the
/// diff arrives before the provider finishes, or the reader opens Summary.
struct RequestControls: View {
    @EnvironmentObject private var model: DesktopModel

    var body: some View {
        if model.disconnected || model.paused || model.generating || model.providerFailure != nil {
            HStack(spacing: FlightDeck.Spacing.row) {
                if model.steering {
                    Text("Steering…")
                } else if model.disconnected {
                    Text("Disconnected")
                    Button("Reconnect") { model.runCommand(.reconnect) }
                } else if let failure = model.providerFailure {
                    Text(failure.interruption)
                    if !failure.needsProviderSignIn {
                        Button("Retry") { model.runCommand(.retry) }
                    }
                } else if model.paused {
                    Label("Paused", systemImage: "pause.circle")
                    Button("Resume") { model.runCommand(.resume) }
                        .help("Resume without sending the draft")
                } else if model.stopping {
                    Text("Pausing…")
                } else if let progress = model.progress {
                    Text(progress)
                    Button("Pause") { model.runCommand(.pause) }
                        .accessibilityLabel("Pause request")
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
        } else if model.paused || model.providerFailure != nil || model.disconnected {
            VStack(alignment: .leading, spacing: FlightDeck.Spacing.small) {
                if let recovery = model.historyRecovery {
                    HStack {
                        Label(Provider.label(recovery.slot) + " unavailable", systemImage: "bolt.slash")
                            .font(FlightDeck.TypeScale.label)
                        Spacer()
                        Button("Reconnect…") { model.reconnect() }
                    }
                    Text("Reconnect or choose another provider to send. Your draft stays on this Mac.")
                        .foregroundStyle(FlightDeck.muted)
                        .fixedSize(horizontal: false, vertical: true)
                    DisclosureGroup("Connection details") {
                        Text(recovery.reason).textSelection(.enabled).foregroundStyle(FlightDeck.muted)
                    }.disclosureGroupStyle(SectionDisclosureStyle())
                } else if let issue = model.connectionIssue {
                    HStack {
                        Text("Disconnected").help(issue).accessibilityHint(issue)
                        Spacer()
                        Button("Reconnect") { model.runCommand(.reconnect) }
                    }
                } else if let failure = model.providerFailure {
                    HStack(alignment: .firstTextBaseline) {
                        if let detail = failure.detail, !detail.isEmpty {
                            DisclosureGroup(failure.interruption) {
                                Text(verbatim: detail).foregroundStyle(FlightDeck.muted)
                                    .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                            }
                        } else { Text(failure.interruption) }
                        Spacer()
                        Button("Retry") { model.runCommand(.retry) }
                            .help("Retry the previous request without sending the draft")
                    }
                    if failure.needsProviderSignIn {
                        Button(model.activeConnection == nil ? "Reload Configuration" : "Connect Provider…") {
                            model.repairProvider()
                        }
                    }
                } else {
                    HStack {
                        Label("Paused", systemImage: "pause.circle").foregroundStyle(FlightDeck.text)
                        Spacer()
                        Button("Resume") { model.runCommand(.resume) }
                            .help("Resume the paused request without sending the draft")
                    }
                }
                if let request = model.transcript.messages.last(where: { $0.kind == "user" }),
                   let applied = model.review.linkedEdits(for: request.sequence).first(where: { $0.state == .applied }) {
                    Button("View applied changes") { model.showEdits(applied) }
                }
                if model.paused && model.draft.isEmpty && model.annotations.isEmpty {
                    Text("Resume or type a correction to steer this request.").foregroundStyle(FlightDeck.muted)
                } else if model.historyRecovery == nil && (!model.draft.isEmpty || !model.annotations.isEmpty) {
                    Text(model.paused ? "Resume keeps your draft. Steer sends it and resumes." : "Your draft stays unsent.").foregroundStyle(FlightDeck.muted)
                }
            }
            .font(FlightDeck.TypeScale.interface)
            .foregroundStyle(FlightDeck.warning)
            .disabled(model.busy)
            .padding(FlightDeck.Spacing.row)
            .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            .padding(.horizontal, FlightDeck.Spacing.panel)
            .frame(maxWidth: 820)
        }
    }
}

extension Event {
    var replyMetrics: [String] {
        var parts = [String]()
        if let generation {
            parts.append(generation.outputTokens.formatted() + " output tokens")
        }
        if let ms = turnElapsedMs, ms > 0 {
            if ms < 1000 { parts.append("\(ms) ms") }
            else if ms >= 60_000 { parts.append("\(ms / 60_000)m \(ms / 1000 % 60)s") }
            else { parts.append((Double(ms) / 1000).formatted(.number.precision(.fractionLength(1))) + "s") }
        }
        if let speed = generation?.tokensPerSecond {
            parts.append(speed.formatted(.number.precision(.fractionLength(1))) + " tok/s")
        }
        return parts
    }
}
