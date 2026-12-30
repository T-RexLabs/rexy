import RexyClient
import SwiftUI

private extension FileAccess {
    var title: String {
        switch self {
        case .readOnly: "Read only"
        case .editFiles: "Edit files"
        case .review: "Ask before editing"
        }
    }
}

struct WorkspaceStatus: View {
    @EnvironmentObject private var model: DesktopModel
    @State private var branch: String?

    var body: some View {
        HStack(spacing: 8) {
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
                }.help("\(repo.branch) · \(repo.changed.count) changed paths")
            }
            Spacer(minLength: 0)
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
            Menu {
                Picker("File access", selection: Binding(get: { model.review.access }, set: model.changeAccess)) {
                    ForEach(FileAccess.allCases, id: \.self) { choice in
                        Text(choice.title).tag(choice)
                    }
                }.pickerStyle(.inline)
                Divider()
                Text("Also applies to new chats in this project.")
            } label: {
                Label(model.review.access.title, systemImage: "shield")
            }
            .fixedSize()
            .disabled(model.paused)
            .help("File access for this chat and new chats in this project. Deletions require approval.")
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
