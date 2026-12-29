import RexyClient
import SwiftUI

extension EventPage {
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

    var operationTitle: String {
        if name == "workspace.list", toolLabel == "List ." { return "List project files" }
        if let toolLabel, !toolLabel.isEmpty { return toolLabel }
        switch name {
        case "workspace.read": return "Read file"
        case "workspace.search": return "Search project"
        case "workspace.list": return "List files"
        case "workspace.edit", "workspace.replace", "workspace.apply_patch": return "Request changes"
        case "tools.execute": return "Run tool program"
        default: return name ?? "Tool"
        }
    }
}

struct ActivityRow: View {
    let events: [Event]

    static func summary(_ events: [Event]) -> String {
        let failures = events.filter { $0.outcome == "failed" }.count
        let uncertain = events.filter { $0.outcome != "succeeded" && $0.outcome != "failed" }.count
        if failures > 0 || uncertain > 0 {
            var results = [events.count == 1 ? "1 action" : "\(events.count) actions"]
            if failures > 0 { results.append("\(failures) failed") }
            if uncertain > 0 { results.append("\(uncertain) unconfirmed") }
            return results.joined(separator: " · ")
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
        DisclosureGroup {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(events) { event in
                    let success = event.outcome == "succeeded"
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Image(systemName: success ? "checkmark" : "exclamationmark.triangle")
                            .foregroundStyle(success ? FlightDeck.muted : FlightDeck.warning)
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(verbatim: event.operationTitle)
                            if !success {
                                Text(event.outcome == "failed" ? "Failed" : "Outcome unconfirmed")
                                    .foregroundStyle(FlightDeck.warning)
                            }
                            if let summary = event.toolSummary { Text(verbatim: summary) }
                        }
                    }
                    .accessibilityElement(children: .combine)
                }
            }
            .padding(.vertical, 6)
            .frame(maxWidth: .infinity, alignment: .leading)
        } label: {
            Label(Self.summary(events), systemImage: "checklist").lineLimit(2)
        }
        .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
    }
}

struct RequestRecovery: View {
    @EnvironmentObject private var model: DesktopModel

    var body: some View {
        if model.paused || model.providerFailure != nil || model.disconnected {
            VStack(alignment: .leading, spacing: 7) {
                if let issue = model.connectionIssue {
                    HStack {
                        Text("Disconnected").help(issue)
                        Spacer()
                        Button("Reconnect") { model.reconnect() }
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
                        Button("Retry") { model.resumeGeneration() }
                            .help("Retry the previous request without sending the draft")
                    }
                    if failure.needsProviderSignIn {
                        Button(model.activeConnection == nil ? "Reload Configuration" : "Connect Provider…") {
                            model.repairProvider()
                        }
                    }
                } else {
                    HStack {
                        Label("Request paused", systemImage: "pause.circle")
                        Spacer()
                        Button("Resume") { model.resumeGeneration() }
                            .help("Resume the paused request without sending the draft")
                    }
                }
                if !model.draft.isEmpty || !model.annotations.isEmpty {
                    Text("Your draft stays unsent.").foregroundStyle(FlightDeck.muted)
                }
            }
            .font(FlightDeck.TypeScale.interface)
            .foregroundStyle(FlightDeck.warning)
            .disabled(model.busy)
            .padding(12)
            .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            .padding(.horizontal, 16)
            .frame(maxWidth: 820)
        }
    }
}
