import AppKit
import UniformTypeIdentifiers
import RexyClient
import SwiftUI

struct Discussion: Identifiable, Equatable {
    enum Source: Equatable {
        case current(sequence: Int64, messageId: String)
        case moved(chat: String)
    }

    let id: String
    let source: Source
    let text: String

    var messageId: String? {
        guard case .current(_, let message) = source else { return nil }
        return message
    }

    var request: String {
        if case .moved = source { return "Earlier discussion for context only:\n" + text }
        return text
    }
}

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

    // A revision belongs to the reviewed diff. The chat draft is opt-in.
    func revisionInput(for edit: EditSummary, feedback: String, includeDraft: Bool)
        -> (message: String, notes: [Annotation]) {
        let notes = annotations.filter { $0.reviewLine?.belongs(to: edit) ?? includeDraft }
        let text = [feedback, includeDraft ? draft : ""].filter { !$0.isEmpty }.joined(separator: "\n\n")
        return (Annotation.message(text, with: notes), notes)
    }

    var showsComposerProposal: Bool {
        guard hasProject, !localDraft, !disconnected, review.access != .editFiles,
              !options.plan, !annotations.isEmpty, !review.showingDraft, !offline || proposalIssue == nil else { return false }
        // Keep a route back to a different edit, but only one action for the open diff.
        if let target = commentTarget, review.access == .review, visibleEditID == target.id { return false }
        return true
    }

    var proposalAction: String {
        if let commentTarget { return "Revise #\(commentTarget.id)…" }
        return review.access == .readOnly ? "Set up review…" : "Propose changes…"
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
        if annotations.contains(where: { $0.reviewLine != nil }) && commentTarget == nil {
            return "Keep comments from one available proposal to request a revision."
        }
        if options.plan && commentTarget == nil { return "Remove Plan once to propose changes from this draft." }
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
    var previous: Discussion? = nil
    @State private var includeDraft = false
    @State private var extraInstructions = ""
    private var feedback: Binding<String> {
        guard let revision else { return $extraInstructions }
        return Binding(get: { model.review.feedback(for: revision) },
                       set: { model.review.setFeedback($0, for: revision) })
    }

    private var clarification: String { feedback.wrappedValue }
    @FocusState private var editingFeedback: Bool
    @State private var path = ""
    @State private var selector = ""
    @State private var problem: String?

    private var request: Result<Prompt, Error> {
        Result {
            if let revision {
                if model.review.loading { throw ClientError("Loading the original diff…") }
                if let issue = model.revisionIssue(for: revision) { throw ClientError(issue) }
                let input = model.revisionInput(for: revision, feedback: clarification, includeDraft: includeDraft)
                return try ReviewRequest.revision(of: revision, feedback: input.message)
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
        let notes = revision.map {
            model.revisionInput(for: $0, feedback: clarification, includeDraft: includeDraft).notes
        } ?? (previous == nil ? model.annotations : [])
        return VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text(action).font(FlightDeck.TypeScale.title)
                Spacer()
                Label(model.projectName, systemImage: "folder").lineLimit(1).truncationMode(.middle)
                    .foregroundStyle(FlightDeck.muted).help(model.root?.path ?? "")
            }
            if let revision {
                Text("#\(revision.id) · \(revision.path) · \(model.review.status(revision))")
                    .font(FlightDeck.TypeScale.label).lineLimit(1).truncationMode(.middle)
                if !model.draft.isEmpty || model.annotations.contains(where: { $0.reviewLine == nil }) {
                    let attachments = model.annotations.contains { $0.reviewLine == nil }
                    Toggle(attachments ? "Include draft and other attachments" : "Include chat draft", isOn: $includeDraft)
                }
            } else if let previous {
                let text = previous.text
                Text(previous.messageId == nil ? "From Chats" : "From the last answer").font(FlightDeck.TypeScale.label)
                Text(verbatim: ReviewRequest.chatCaption(text) ?? text)
                    .lineLimit(3).foregroundStyle(FlightDeck.muted)
                if text.contains(" · Web "), previous.messageId.flatMap({ model.tabs.previewTab(for: $0) }) == nil {
                    Text("The original page is no longer linked. The saved selection may be out of date.")
                        .foregroundStyle(FlightDeck.warning)
                }
            } else {
                proposalOptions
            }
            if !notes.isEmpty || (previous == nil && (revision == nil || includeDraft) && !model.draft.isEmpty) {
                let summary = VStack(alignment: .leading, spacing: 6) {
                    if (revision == nil || includeDraft) && !model.draft.isEmpty {
                        Text(verbatim: model.draft).lineLimit(3)
                    }
                    ForEach(notes) { pin in
                        Label(pin.targetTitle, systemImage: pin.image == nil ? "paperclip" : "photo")
                            .lineLimit(1).truncationMode(.middle)
                        if !pin.note.isEmpty { Text(verbatim: pin.note).foregroundStyle(FlightDeck.muted) }
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
                ViewThatFits(in: .vertical) {
                    summary.fixedSize(horizontal: false, vertical: true)
                    ScrollView { summary }.frame(height: 88)
                }.frame(maxHeight: 88).fixedSize(horizontal: false, vertical: true)
            }
            if previous != nil || revision != nil {
                let optional = revision == nil || !notes.isEmpty || (includeDraft && !model.draft.isEmpty)
                ConversationField(prompt: optional ? "Additional instructions (optional)" : "What should change?",
                                  text: feedback)
                    .lineLimit(2...4).focused($editingFeedback)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(12)
                    .background(FlightDeck.background, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
                    .onAppear { editingFeedback = true }
            }
            if let problem { Text(problem).foregroundStyle(FlightDeck.warning) }
            switch preview {
            case .success(let prompt):
                DisclosureGroup("Preview request") {
                    ScrollView {
                        Text(verbatim: prompt.text).font(FlightDeck.TypeScale.code)
                            .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                    }.padding(8).frame(height: 124).background(FlightDeck.background)
                }
                .disclosureGroupStyle(SectionDisclosureStyle())
            case .failure(let error):
                if revision == nil || !clarification.isEmpty || !notes.isEmpty || includeDraft ||
                    revision.flatMap(model.revisionIssue) != nil {
                    Text(error.localizedDescription).foregroundStyle(FlightDeck.warning)
                }
            }
            Divider()
            if model.tabs.hasUnfinishedNote {
                Text("Save or cancel the open page note before sending.").foregroundStyle(FlightDeck.warning)
            }
            if previous != nil {
                Text("Your draft stays separate. Images won’t be resent.").foregroundStyle(FlightDeck.muted)
            }
            Label {
                Text(notice).fixedSize(horizontal: false, vertical: true)
            } icon: { Image(systemName: "shield") }
            HStack {
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Spacer()
                Button(model.review.enabled ? action : (revision == nil ? "Switch and propose" : "Switch and revise")) {
                    guard case .success(let prompt) = preview else { return }
                    dismiss()
                    model.send(proposal: prompt, revising: revision, previous: previous,
                               feedback: clarification, includeDraft: includeDraft)
                }
                .buttonStyle(.borderedProminent)
                .disabled((try? preview.get()) == nil || model.disconnected || model.busy ||
                          model.generating || model.paused || model.tabs.hasUnfinishedNote)
            }
        }
        .padding(20)
        .frame(width: 490)
        .background(FlightDeck.field)
    }

    private var notice: String {
        if !model.review.enabled {
            return "This chat will switch from \(model.review.access.title) to Ask before editing for this and future requests. You review each proposal before files change."
        }
        if let revision {
            if revision.state == .pending {
                return "You can still decide on #\(revision.id). The alternative needs its own approval."
            }
            return "This leaves #\(revision.id) unchanged. You review the new proposal separately."
        }
        return "You approve each proposal before files change."
    }

    @ViewBuilder private var proposalOptions: some View {
        if model.offline {
            Text("Offline example · Append a CSS translate rule for one dragged element. Choose the stylesheet and enter the selector that should move.")
                .foregroundStyle(FlightDeck.working)
            TextField("Selector, e.g. .headline", text: $selector)
        } else {
            Text("Your provider can inspect this project to prepare a diff.").foregroundStyle(FlightDeck.muted)
        }
        HStack {
            Button(model.offline ? "Choose CSS File…" : "Choose Source Hint…") { choose() }
            Text(path.isEmpty ? (model.offline ? "Required" : "Optional") : path)
                .lineLimit(1).truncationMode(.middle).foregroundStyle(FlightDeck.muted)
                .help(path)
            if !path.isEmpty {
                Button { path = "" } label: { Image(systemName: "xmark.circle") }
                    .iconControl("Clear file selection")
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
