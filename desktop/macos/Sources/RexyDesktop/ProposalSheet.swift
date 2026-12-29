import AppKit
import UniformTypeIdentifiers
import RexyClient
import SwiftUI

extension DesktopModel {
    // A group of comments on one diff has a specific parent, even if the
    // user has moved on to another proposal in the review pane.
    var commentTarget: EditSummary? {
        let links = annotations.compactMap(\.reviewLine)
        guard !offline, let first = links.first,
              let edit = review.items.first(where: first.belongs),
              edit.state.canRevise,
              links.allSatisfy({ $0.belongs(to: edit) }) else { return nil }
        return edit
    }

    var proposalAction: String {
        commentTarget.map { "Revise #\($0.id)…" } ?? "Propose changes…"
    }

    func revisionIssue(for edit: EditSummary) -> String? {
        guard !offline, review.current == edit, !review.loading, review.issue == nil,
              review.displayed?.edit.digest == edit.digest, review.displayed?.edit.id == edit.id else {
            return "Reopen the selected proposal before requesting a revision."
        }
        if let other = annotations.compactMap(\.reviewLine).first(where: { !$0.belongs(to: edit) }) {
            return "A comment belongs to #\(other.proposal). Return to that proposal or remove its comment before revising #\(edit.id)."
        }
        return nil
    }

    var proposalIssue: String? {
        if disconnected { return "Reconnect before proposing changes." }
        if paused { return "Resume the paused request before proposing changes." }
        if generating { return "Wait for the current response before proposing changes." }
        if localDraft { return "Connect a provider to propose changes." }
        if !hasProject && sessionID != nil { return "Choose a project to propose changes." }
        if annotations.isEmpty { return "Attach a target or file to review first." }
        if offline && (annotations.count != 1 || ReviewRequest.offlineOffset(annotations.first?.selection) == nil) {
            return "Offline proposals require one dragged web element. Use a provider for other notes."
        }
        return nil
    }

    func requestProposal() {
        guard !busy, sessionID != nil else { return }
        if let proposalIssue {
            error = proposalIssue
            return
        }
        if let edit = commentTarget {
            showEdits(edit, line: annotations.compactMap(\.reviewLine).first?.lineID)
            review.revision = edit
        } else {
            proposing = true
        }
    }
}

struct ProposalSheet: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    var revision: EditSummary? = nil
    var previous: Event? = nil
    @State private var clarification = ""
    @FocusState private var editingFeedback: Bool
    @State private var path = ""
    @State private var selector = ""
    @State private var problem: String?

    private var request: Result<Prompt, Error> {
        Result {
            if let revision {
                if model.review.loading { throw ClientError("Loading the original diff…") }
                if let issue = model.revisionIssue(for: revision) { throw ClientError(issue) }
                return try ReviewRequest.revision(of: revision, feedback: model.reviewMessage)
            }
            if let previous {
                return try model.prepareChanges(from: previous, feedback: clarification)
            }
            if let issue = model.proposalIssue { throw ClientError(issue) }
            if model.offline, let move = model.annotations.first?.selection {
                return try ReviewRequest.offlineMove(message: model.reviewMessage, path: path, selector: selector,
                                                     selection: move)
            }
            return try ReviewRequest.proposal(message: model.reviewMessage, path: path)
        }
    }

    var body: some View {
        let preview = request
        let action = revision == nil ? "Propose changes" : "Request revision"
        return VStack(alignment: .leading, spacing: 16) {
            Label(action, systemImage: "arrow.triangle.branch").font(FlightDeck.TypeScale.title)
            if let revision {
                Text("#\(revision.id) · \(revision.path)").font(FlightDeck.TypeScale.label).lineLimit(1).truncationMode(.middle)
                Text(revision.state == .pending
                     ? "The original stays pending. Rexy will send your feedback and attachments to request a separate alternative. Each diff needs its own approval."
                     : "The original stays \(revision.state.label.lowercased()). Rexy will send your draft and attachments to the provider. Any new diff needs your approval.")
                    .foregroundStyle(FlightDeck.muted)
                ConversationField(prompt: "What should change?", text: $model.draft)
                    .lineLimit(3...5)
                    .focused($editingFeedback)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(12)
                    .background(FlightDeck.background, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
                    .onAppear { editingFeedback = true }
            } else if let previous {
                Text("Use the last answer and the original request below. Your current draft stays separate. Images are not resent.")
                reviewNotice
                if let id = previous.messageId, model.tabs.previewTab(for: id) == nil,
                   previous.text?.contains(" · Web ") == true {
                    Text("The original page is no longer linked. The saved selection may be out of date.")
                        .foregroundStyle(FlightDeck.warning)
                }
                ConversationField(prompt: "Additional instructions (optional)", text: $clarification)
                    .lineLimit(2...4).padding(10).background(FlightDeck.background)
            } else {
                proposalOptions
            }
            if previous == nil && !model.annotations.isEmpty {
                Text("Attachments · \(model.annotations.count)   Images · \(model.annotations.compactMap(\.image).count)")
                    .foregroundStyle(FlightDeck.muted)
            }
            if let problem { Text(problem).foregroundStyle(FlightDeck.warning) }
            switch preview {
            case .success(let prompt):
                Text("Request · \(prompt.text.utf8.count) bytes").font(FlightDeck.TypeScale.label)
                ScrollView {
                    Text(verbatim: prompt.text).font(FlightDeck.TypeScale.code)
                        .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding(12)
                .frame(height: 155)
                .background(FlightDeck.background, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
            case .failure(let error):
                Text(error.localizedDescription).foregroundStyle(FlightDeck.warning)
                    .frame(minHeight: revision == nil ? nil : 185, alignment: .topLeading)
            }
            HStack {
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Spacer()
                Button(action) {
                    guard case .success(let prompt) = preview else { return }
                    dismiss()
                    model.send(proposal: prompt, revising: revision, previous: previous, feedback: clarification)
                }
                .buttonStyle(.borderedProminent)
                .disabled((try? preview.get()) == nil || model.disconnected || model.busy ||
                          (revision != nil && (model.generating || model.paused)))
            }
        }
        .padding(24)
        .frame(width: 520)
        .background(FlightDeck.field)
    }

    private var reviewNotice: some View {
        Text(model.review.enabled
             ? "You approve each edit before Rexy applies it."
             : "Sending enables edit proposals for the rest of this chat. Each edit needs your approval.")
            .foregroundStyle(FlightDeck.muted)
    }

    @ViewBuilder private var proposalOptions: some View {
        reviewNotice
        if model.offline {
            Text("Offline example · Append a CSS translate rule for one dragged element. Choose the stylesheet and enter the selector that should move.")
                .foregroundStyle(FlightDeck.working)
            TextField("Selector, e.g. .headline", text: $selector)
        } else {
            Text("Your configured provider receives the request below and can inspect the project. Give a source hint if several elements might match.")
        }
        HStack {
            Button(model.offline ? "Choose CSS File…" : "Choose Source Hint…") { choose() }
            Text(path.isEmpty ? (model.offline ? "Required" : "Optional") : path)
                .lineLimit(1).truncationMode(.middle).foregroundStyle(FlightDeck.muted)
                .help(path)
            if !path.isEmpty {
                Button { path = "" } label: { Image(systemName: "xmark.circle") }
                    .buttonStyle(.plain)
            }
        }
    }

    private func choose() {
        guard let root = model.root?.resolvingSymlinksInPath() else { return }
        let panel = NSOpenPanel()
        panel.directoryURL = root
        if model.offline, let css = UTType(filenameExtension: "css") {
            panel.allowedContentTypes = [css]
        }
        guard panel.runModal() == .OK, let url = panel.url?.resolvingSymlinksInPath() else { return }
        guard url.pathComponents.starts(with: root.pathComponents),
              !model.offline || url.pathExtension.lowercased() == "css" else {
            problem = model.offline ? "Select a CSS file inside this project." : "Select a file inside this project."
            return
        }
        problem = nil
        path = url.pathComponents.dropFirst(root.pathComponents.count).joined(separator: "/")
    }
}
