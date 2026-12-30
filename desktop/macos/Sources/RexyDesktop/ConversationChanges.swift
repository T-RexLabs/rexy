import RexyClient
import SwiftUI

struct RequestUndoButton: View {
    @EnvironmentObject private var model: DesktopModel
    let request: Int64

    var body: some View {
        let review = model.review
        if review.access != .readOnly, let group = review.requestUndo(request) {
            let action = review.access == .review
                ? (group.redo ? "Propose redo" : "Propose undo")
                : (group.redo ? "Redo" : "Undo")
            let stale = group.edits.contains { review.changedOutside.contains($0.path) }
            Button { model.undoEdit(group.target) } label: {
                Label("\(action) \(group.edits.count) edits",
                      systemImage: group.redo ? "arrow.uturn.forward" : "arrow.uturn.backward")
            }
            .disabled(!model.canUndoEdit || stale)
            .help(stale ? "The files changed. Refresh the comparison in Summary."
                  : "\(action) all edits from this request")
        }
    }
}

struct UndoEditButton: View {
    @EnvironmentObject private var model: DesktopModel
    let edit: EditSummary

    var body: some View {
        if model.review.access != .readOnly {
            let reversal = model.review.reversal(of: edit)
            let action = model.review.access == .review
                ? (reversal.undone ? "Propose redo" : "Propose undo")
                : (reversal.undone ? "Redo" : "Undo")
            let grouped = reversal.target.id != edit.id && model.review.items.contains {
                $0.state == .applied && $0.undoEdits?.contains(edit.id) == true
            }
            Button { model.undoEdit(UndoTarget(edit: reversal.target)) } label: {
                Label(action, systemImage: reversal.undone ? "arrow.uturn.forward" : "arrow.uturn.backward")
            }
            .disabled(grouped || !model.canUndoEdit || model.review.changedOutside.contains(edit.path))
            .help(grouped ? "Use the conversation to reverse these edits together." :
                  model.review.changedOutside.contains(edit.path)
                  ? "The file changed. Refresh the comparison in Summary."
                  : "\(action) #\(edit.id) · \(edit.path)")
            .accessibilityLabel("\(action) edit #\(edit.id)")
        }
    }
}

struct ConversationChanges: View {
    @EnvironmentObject private var model: DesktopModel
    let review: ReviewModel
    @State private var selectedVisit: String?

    static func visits(_ chats: [EarlierChat], project: URL?) -> [EarlierChat] {
        guard let project else { return [] }
        return chats.filter { $0.path == project.path }
    }

    var body: some View {
        let visits = Self.visits(model.previous, project: model.hasProject ? model.root : nil)
        let prior = visits.first { $0.id == selectedVisit }
        VStack(spacing: 0) {
            HStack {
                if visits.isEmpty {
                    Text(model.previous.isEmpty || !model.hasProject ? "Changes in this chat" : "Changes since moving here")
                        .font(FlightDeck.TypeScale.heading)
                } else {
                    Picker("Compare changes", selection: $selectedVisit) {
                        Text("Since returning to \(model.projectName)").tag(String?.none)
                        ForEach(Array(visits.enumerated()), id: \.element.id) { index, visit in
                            let suffix = visits.count > 1 ? " · Visit \(index + 1)" : ""
                            Text("Earlier in \(model.projectName)\(suffix)").tag(Optional(visit.id))
                        }
                    }
                    .labelsHidden()
                    .frame(maxWidth: 320)
                    if prior != nil { Text("Read only").foregroundStyle(FlightDeck.muted) }
                }
                Spacer()
                Button { review.update = UUID() } label: {
                    Label("Refresh comparison", systemImage: "arrow.clockwise").labelStyle(.iconOnly)
                }
                .buttonStyle(.plain)
                .help("Check the current files")
            }.padding(12)
            // Replace the entire file list on a scope change. Old revert
            // controls must never be shown against a different comparison.
            ChangeList(review: review, earlier: prior?.id).id(prior?.id)
        }
    }
}

private struct ChangeList: View {
    @EnvironmentObject private var model: DesktopModel
    let review: ReviewModel
    let earlier: String?
    @State private var files: [FileChange]?
    @State private var error: String?
    @State private var collapsed = Set<String>()

    var body: some View {
        VStack(spacing: 0) {
            if let error {
                ContentUnavailableView("Comparison unavailable", systemImage: "exclamationmark.triangle",
                                       description: Text(error))
            } else if let files {
                if files.isEmpty {
                    ContentUnavailableView("No net changes", systemImage: "doc.on.doc",
                        description: Text(earlier != nil ? "No changes remain from that visit." :
                            review.items.contains { $0.state == .applied } ? "The applied edits cancel each other out." :
                            "Applied edits appear here. Pending proposals are in Edits."))
                } else {
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 12) {
                            ForEach(files) { file in
                                VStack(spacing: 0) {
                                    header(file)
                                    if !collapsed.contains(file.path) {
                                        if let reason = file.blocked {
                                            Text(reason).foregroundStyle(FlightDeck.warning)
                                                .frame(maxWidth: .infinity, alignment: .leading).padding(10)
                                        }
                                        if let blocks = file.blocks {
                                            ForEach(blocks.indices, id: \.self) { index in
                                                block(blocks[index], file: file, index: index)
                                            }
                                        }
                                    }
                                }
                                .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
                                .clipShape(RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
                            }
                        }.padding(.horizontal, 12).padding(.bottom, 12)
                    }
                }
            } else {
                Spacer()
                ProgressView("Comparing files…")
                Spacer()
            }
        }
        .font(FlightDeck.TypeScale.secondary)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: review.update) {
            guard let workspace = model.workspace, let session = model.sessionID else {
                error = "Reconnect to the project to compare files."
                return
            }
            do {
                let result: [FileChange]
                if let earlier {
                    result = try await workspace.earlierChanges(earlier)
                } else {
                    result = try await workspace.changes(session)
                }
                guard !Task.isCancelled, review === model.review else { return }
                error = nil
                if earlier == nil {
                    review.changedOutside = Set(result.filter { $0.blocked != nil && $0.digest != nil }.map(\.path))
                }
                files = result
            } catch {
                if !Task.isCancelled { self.error = error.localizedDescription }
            }
        }
    }

    private func header(_ file: FileChange) -> some View {
        HStack {
            Button {
                if !collapsed.insert(file.path).inserted { collapsed.remove(file.path) }
            } label: {
                HStack {
                    Image(systemName: collapsed.contains(file.path) ? "chevron.right" : "chevron.down")
                        .frame(width: 14).accessibilityHidden(true)
                    Text(verbatim: file.path).lineLimit(1).truncationMode(.middle)
                    if file.status == "created" { Text("Added").foregroundStyle(FlightDeck.success) }
                    if file.status == "deleted" { Text("Deleted").foregroundStyle(FlightDeck.error) }
                    Spacer(minLength: 0)
                }
            }
            .buttonStyle(ControlStyle())
            .accessibilityValue(collapsed.contains(file.path) ? "Collapsed" : "Expanded")
            .help(file.path)
            if earlier == nil, let target = UndoTarget(file: file), review.access != .readOnly {
                let proposal = review.access == .review || file.status == "created"
                Button(proposal ? "Propose revert" : "Revert file") { model.undoEdit(target) }
                    .disabled(!model.canUndoEdit)
                    .help(file.status == "created" ? "Review deletion of this file" : "Restore the file from before this chat’s edits")
            }
        }
        .padding(10).background(FlightDeck.panel)
    }

    private func block(_ text: String, file: FileChange, index: Int) -> some View {
        let diff = UnifiedDiff(text)
        return VStack(spacing: 0) {
            HStack {
                if let line = diff.lines.compactMap({ $0.new ?? $0.old }).first {
                    Text("Line \(line)").foregroundStyle(FlightDeck.muted)
                }
                Text("+\(diff.additions)").foregroundStyle(FlightDeck.success)
                Text("−\(diff.deletions)").foregroundStyle(FlightDeck.error)
                Spacer()
                if earlier == nil, file.status == "modified", (file.blocks?.count ?? 0) > 1, review.access != .readOnly,
                   let target = UndoTarget(file: file, section: index) {
                    let action = review.access == .review ? "Propose revert" : "Revert change"
                    Button(action) { model.undoEdit(target) }
                        .disabled(!model.canUndoEdit)
                        .accessibilityLabel("\(action) \(index + 1) in \(file.path)")
                }
            }.padding(.horizontal, 10).frame(minHeight: 34)
            ForEach(diff.lines.dropFirst()) { line in
                if !line.text.isEmpty {
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Text((line.new ?? line.old).map(String.init) ?? "")
                            .foregroundStyle(FlightDeck.muted).frame(minWidth: 32, alignment: .trailing)
                        Text(verbatim: line.text).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 0)
                    }
                    .font(FlightDeck.TypeScale.code)
                    .padding(.vertical, 3).padding(.trailing, 8)
                    .background(line.style == .removed ? FlightDeck.removedBackground :
                                line.style == .added ? FlightDeck.addedBackground : FlightDeck.field)
                }
            }
        }
    }
}
