import RexyClient
import SwiftUI

struct WorkspaceStatus: View {
    @EnvironmentObject private var model: DesktopModel
    @State private var branch: String?
    @State private var review = false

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
                    }.disabled(!repo.changed.isEmpty || model.review.pending > 0 || model.pendingInWorktree != false)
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
                Text(used.formatted() + (model.tokenLimit.map { " / " + $0.formatted() } ?? " tokens"))
                    .font(FlightDeck.TypeScale.caption.monospacedDigit()).help("Most recent model input and context limit")
            }
            Menu {
                if model.review.enabled {
                    Text("Edits need your approval for this entire chat.")
                    Button("New Read-Only Chat") { model.select(UUID().uuidString) }
                } else {
                    Text("Rexy can read project files.")
                    Button("Allow Edit Proposals…") { review = true }
                }
            } label: {
                Label(model.review.enabled ? "Review edits" : "Read-only", systemImage: "shield")
            }.fixedSize()
        }
        .disabled(model.disconnected || model.busy || model.generating)
        .menuStyle(.borderlessButton).tint(FlightDeck.muted)
        .font(FlightDeck.TypeScale.secondary)
        .confirmationDialog("Allow edit proposals for this chat?", isPresented: $review) {
            Button("Allow Proposals") { model.enterReview() }
        } message: { Text("You approve each edit before Rexy applies it. To return to read-only access, start a new chat.") }
        .confirmationDialog("Switch Git branches?", isPresented: Binding(get: { branch != nil },
            set: { if !$0 { branch = nil } }), presenting: branch) { name in
            Button("Switch to " + name) { model.switchBranch(name) }
        } message: { _ in Text("Git will update files in the working tree. Open source files will reload.") }
    }
}
