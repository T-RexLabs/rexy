import RexyClient
import SwiftUI

extension Provider {
    static func label(_ slot: String) -> String {
        guard let (provider, name) = try? ProviderProfile.parseSlot(slot) else { return "Unknown connection" }
        return name.isEmpty ? provider.name : provider.name + " · " + name
    }
}

struct ModelMenu: View {
    @EnvironmentObject private var model: DesktopModel

    @State private var switchTarget: ModelCatalog.Entry?

    @State private var savedTarget: String?

    private var account: String? {
        model.activeConnection.map(Provider.label)
    }

    private var title: String {
        if model.localDraft { return "Connect provider" }
        if model.offline { return "Offline" }
        guard let choices = model.catalog?.choices else { return account ?? "Reconnect" }
        let current = choices.models.first { $0.id == choices.current && $0.connection == choices.currentConnection }
        return (account ?? current?.provider ?? model.provider?.name ?? "Rexy") + " · " + choices.current
    }

    var body: some View {
        Menu {
            if model.historyConnection != nil {
                ForEach(model.savedProviderSlots.filter { $0 != model.activeConnection }, id: \.self) { slot in
                    Button("Switch to " + Provider.label(slot) + "…") { savedTarget = slot }
                        .disabled(!model.canSwitchProvider)
                }
            }
            Button("Connect Provider…") { model.setupProvider(for: model.root) }
                .disabled(!model.canSwitchProvider)
            Divider()
            if let choices = model.catalog?.choices {
                if let notice = choices.notice { Text(notice) }
                if let account { Text(account) }
                ForEach(model.modelOptions, id: \.self) { entry in
                    Button {
                        if entry.connection == choices.currentConnection { model.chooseModel(entry) }
                        else { switchTarget = entry }
                    } label: {
                        let label = account == nil ? entry.provider + " · " + entry.label : entry.label
                        if choices.current == entry.id && choices.currentConnection == entry.connection {
                            Label(label, systemImage: "checkmark")
                        } else { Text(label) }
                    }
                    .disabled(model.disconnected || !choices.selectable || model.refreshing)
                }
            }
            if let choices = model.catalog?.choices,
               let entry = model.modelOptions.first(where: { $0.id == choices.current && $0.connection == choices.currentConnection }),
               let levels = entry.reasoningEfforts, !levels.isEmpty {
                Menu("Reasoning · " + (choices.currentEffort ?? "default")) {
                    ForEach(["default"] + levels, id: \.self) { effort in
                        Button(effort.capitalized) { model.chooseModel(entry, effort: effort) }
                    }
                }
                .disabled(model.disconnected || !choices.selectable || model.refreshing)
            }
            if !model.offline {
                Button(model.refreshing ? "Refreshing…" : "Refresh Available Models") { model.refreshModels() }
                    .disabled(model.disconnected || model.refreshing)
                Divider()
            }
            if let root = model.root {
                Button("Use Rexy Configuration") { model.openProject(root, offline: false) }
                if !model.offline { Button("Open Offline") { model.openProject(root, offline: true) } }
            }
        } label: {
            HStack(spacing: FlightDeck.Spacing.compact) {
                Image(systemName: model.refreshing ? "arrow.clockwise" : "sparkles")
                Text(title)
                    .lineLimit(1).truncationMode(.middle)
                Image(systemName: "chevron.down").font(FlightDeck.TypeScale.caption)
            }
            .font(FlightDeck.TypeScale.secondary)
        }
        .menuStyle(.button).buttonStyle(ControlStyle()).foregroundStyle(FlightDeck.muted)
        .accessibilityLabel(title)
        .menuIndicator(.hidden)
        .frame(maxWidth: 242, alignment: .leading)
        .fixedSize(horizontal: false, vertical: true)
        .layoutPriority(-1)
        .disabled(model.busy || model.generating || model.paused || !model.waiting.isEmpty)
        .help(title + " · Choose a model or connect a provider")
        .confirmationDialog("Switch this chat to another provider?", isPresented: Binding(
            get: { savedTarget != nil }, set: { if !$0 { savedTarget = nil } }
        ), presenting: savedTarget) { slot in
            Button("Switch to " + Provider.label(slot)) { model.switchProvider(to: slot) }
        } message: { slot in
            Text("Your next message or retry can share this conversation, attachments, enabled sources and project context with \(Provider.label(slot)). Switching sends nothing.")
        }
        .confirmationDialog("Switch provider for this conversation?", isPresented: Binding(
            get: { switchTarget != nil }, set: { if !$0 { switchTarget = nil } }
        ), presenting: switchTarget) { entry in
            Button("Switch to " + entry.provider) { model.chooseModel(entry) }
        } message: { entry in
            Text("Conversation history and project context may be sent to \(entry.provider). A stopped request may be retried.")
        }
    }
}
