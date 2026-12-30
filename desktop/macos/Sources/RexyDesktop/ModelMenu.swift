import RexyClient
import SwiftUI

struct ModelMenu: View {
    @EnvironmentObject private var model: DesktopModel

    @State private var switchTarget: ModelCatalog.Entry?

    private var account: String? {
        guard let profile = model.activeProfile else { return nil }
        let parts = profile.connection.split(separator: "-", maxSplits: 1)
        return profile.provider.name + (parts.count == 2 ? " · " + parts[1] : "")
    }

    private var title: String {
        if model.localDraft { return "Connect provider" }
        if model.offline { return "Offline" }
        guard let choices = model.catalog?.choices else { return "Reconnect" }
        let current = choices.models.first { $0.id == choices.current && $0.connection == choices.currentConnection }
        return (account ?? current?.provider ?? model.provider?.name ?? "Rexy") + " · " + choices.current
    }

    var body: some View {
        Menu {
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
            Button("Connect Provider…") { model.setupProvider(for: model.root) }
            if let root = model.root {
                Button("Use Rexy Configuration") { model.openProject(root, offline: false) }
                if !model.offline { Button("Open Offline") { model.openProject(root, offline: true) } }
            }
        } label: {
            HStack(spacing: 5) {
                Image(systemName: model.refreshing ? "arrow.clockwise" : "sparkles")
                Text(model.offline ? title : model.catalog?.choices.current ?? title)
                    .lineLimit(1).truncationMode(.middle)
            }
            .font(FlightDeck.TypeScale.secondary)
        }
        .menuStyle(.borderlessButton).tint(FlightDeck.muted)
        .accessibilityLabel(title)
        .menuIndicator(.visible)
        .frame(maxWidth: 168, alignment: .leading)
        .fixedSize(horizontal: false, vertical: true)
        .disabled(model.busy || model.generating || model.paused || !model.waiting.isEmpty)
        .help(title + " · Choose a model or connect a provider")
        .confirmationDialog("Switch provider for this conversation?", isPresented: Binding(
            get: { switchTarget != nil }, set: { if !$0 { switchTarget = nil } }
        ), presenting: switchTarget) { entry in
            Button("Switch to " + entry.provider) { model.chooseModel(entry) }
        } message: { entry in
            Text("Conversation history and project context may be sent to \(entry.provider). A stopped request may be retried.")
        }
    }
}
