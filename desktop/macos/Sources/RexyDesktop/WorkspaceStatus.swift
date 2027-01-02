import RexyClient
import SwiftUI

extension FileAccess {
    var title: String {
        switch self {
        case .readOnly: "Read only"
        case .editFiles: "Edit files"
        case .review: "Ask before editing"
        }
    }
}

private struct AccessChoices: View {
    let title: String
    @Binding var access: FileAccess

    var body: some View {
        Picker(title, selection: $access) {
            ForEach(FileAccess.allCases, id: \.self) { choice in
                Text(choice.title).tag(choice)
            }
        }.pickerStyle(.inline)
    }
}

struct WorkspaceStatus: View {
    @EnvironmentObject private var model: DesktopModel
    @State private var branch: String?

    var body: some View {
        HStack(spacing: 8) {
            Menu {
                AccessChoices(title: "This chat", access: Binding(get: { model.review.access }, set: model.changeAccess))
                if let root = model.root {
                    Divider()
                    Menu("New chats in this project") {
                        AccessChoices(title: model.projectName,
                                      access: Binding(get: { model.newChatAccess },
                                                      set: { model.setNewChatAccess($0, in: root) }))
                    }
                }
            } label: {
                Label(model.review.access.title, systemImage: "shield")
            }
            .fixedSize()
            .disabled(model.paused)
            .help("File access for this chat. Deletions require approval.")
            if let repo = model.repository {
                Menu {
                    Button("Refresh Git Status") { model.refreshGit() }
                    Text("\(repo.changed.count) changed paths")
                    if model.pendingInWorktree == true || model.review.pending > 0 {
                        Text("Resolve pending proposals before switching branches.")
                        if let reviews = model.pendingReviews, !reviews.isEmpty {
                            Menu("Review Pending Changes") {
                                ForEach(reviews, id: \.self) { target in
                                    Button(model.reviewLabel(target)) { model.openPendingReview(target) }
                                }
                            }
                        }
                    } else if model.pendingInWorktree == nil {
                        Text("Proposal status unavailable. Refresh Git status.")
                    }
                    Menu("Switch Branch") {
                        ForEach(repo.branches, id: \.self) { name in
                            Button(name) { branch = name }.disabled(name == repo.branch)
                        }
                    }.disabled(model.hasWorkRunning(in: model.root) || !repo.changed.isEmpty || model.review.pending > 0 || model.pendingInWorktree != false)
                    Menu("Open Worktree Offline") {
                        ForEach(repo.worktrees, id: \.path) { url in
                            Button(url.path) { model.openProject(url, offline: true) }
                        }
                    }
                } label: {
                    Label(repo.branch + (repo.changed.isEmpty ? "" : " •"), systemImage: "point.3.connected.trianglepath.dotted")
                        .lineLimit(1).truncationMode(.middle)
                }
                .frame(maxWidth: 140, alignment: .leading)
                .help("\(repo.branch) · \(repo.changed.count) changed paths")
            }
        }
        .disabled(model.disconnected || model.busy || model.generating)
        .menuStyle(.borderlessButton).tint(FlightDeck.muted)
        .font(FlightDeck.TypeScale.secondary)
        .confirmationDialog("Switch Git branches?", isPresented: Binding(get: { branch != nil },
            set: { if !$0 { branch = nil } }), presenting: branch) { name in
            Button("Switch to " + name) { model.switchBranch(name) }
        } message: { _ in Text("Git will update files in the working tree. Open source files will reload.") }
    }
}

struct RequestUsage: View {
    @EnvironmentObject private var model: DesktopModel

    var body: some View {
        HStack(spacing: 8) {
            Spacer(minLength: 0)
            if model.lastFactCount > 0 {
                let count = model.lastFactCount
                let description = count == 1 ? "1 remembered fact" : "\(count) remembered facts"
                Button {
                    model.libraryFocus = SearchFocus()
                    model.factView = .last
                } label: {
                    Label(String(count), systemImage: "brain").fixedSize()
                }.buttonStyle(ControlStyle())
                    .help("Last request · " + description)
                    .accessibilityLabel("Review " + description + " from the last request")
            }
            if let used = model.inputTokens {
                let usage = used.formatted() + (model.tokenLimit.map { " / " + $0.formatted() } ?? " tokens")
                ViewThatFits(in: .horizontal) {
                    Text(usage).fixedSize()
                    Image(systemName: "gauge.with.dots.needle.33percent")
                }
                .font(FlightDeck.TypeScale.caption.monospacedDigit())
                .help("Most recent model input · " + usage)
                .accessibilityLabel("Most recent model input · " + usage)
            }
        }
        .disabled(model.disconnected || model.busy || model.generating)
    }
}
