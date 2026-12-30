import SwiftUI
import RexyClient

/// The complete replacement is independent of the preview's attachment pagination.
struct NoteDraft: Identifiable {
    let id = UUID()
    let directory: String
    let name: String
    var path: String
    var revision: String?
    let selector: String?
    let section: String?
    var original: String
    var content: String

    var creating: Bool { revision == nil }
    var target: String { name + "/" + path + (section.map { " · " + $0 } ?? "") }
    // A selected range may own the blank lines before the next heading.
    // Restore these before review so Apply writes exactly what was reviewed.
    var replacement: String {
        guard selector != nil else { return content }
        let ending = String(original.reversed().prefix(while: { $0.isNewline }).reversed())
        let trailing = content.reversed().prefix(while: { $0.isNewline }).count
        if trailing >= ending.count { return content }
        return String(content.dropLast(trailing)) + ending
    }

    var problem: String? {
        if path.isEmpty { return "Enter a Markdown filename, such as decisions/launch.md." }
        guard path.utf8.count <= 512, path.lowercased().hasSuffix(".md"),
              !path.contains("\\"), path == path.trimmingCharacters(in: .whitespacesAndNewlines),
              !path.split(separator: "/", omittingEmptySubsequences: false).contains(where: {
                  $0.isEmpty || $0.hasPrefix(".")
              }) else { return "Use a relative .md path without hidden folders or parent references." }
        guard !content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return "Enter some text for the note."
        }
        guard replacement.utf8.count <= 16 * 1024 else { return "Choose a smaller section or shorten the text to 16 KiB." }
        if !creating && replacement.utf8.elementsEqual(original.utf8) { return "No changes yet." }
        return nil
    }

    static func appending(_ reply: String?, to original: String) -> String {
        guard let reply else { return original }
        if original.isEmpty { return reply }
        let line = original.contains("\r\n") ? "\r\n" : "\n"
        let body = reply.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\n", with: line)
        let separator = original.hasSuffix(line + line) ? "" : original.hasSuffix(line) ? line : line + line
        return original + separator + body + (original.hasSuffix(line) ? line : "")
    }
}

struct NoteComparison {
    let current: [String]
    let proposed: [String]
    var removed = Set<Int>()
    var added = Set<Int>()

    init(_ before: String, _ after: String) {
        current = before.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline).map(String.init)
        proposed = after.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline).map(String.init)
        // Keep review responsive even for pathological files with thousands of short lines.
        guard current.count + proposed.count <= 1500 else { return }
        for change in proposed.difference(from: current) {
            switch change {
            case .remove(let index, _, _): removed.insert(index)
            case .insert(let index, _, _): added.insert(index)
            }
        }
    }
}

struct ProjectNoteEditor: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    let chat: SidebarChat
    let workspace: Workspace
    @State var draft: NoteDraft
    let saved: (String) -> Void
    @State private var reviewing = false
    @State private var processing = false
    @State private var failure: String?
    @State private var compareLatest = false
    @State private var discard = false
    @FocusState private var filename: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Label(reviewing ? "Review note" : draft.creating ? "New note" : "Edit note",
                      systemImage: "doc.text").font(FlightDeck.TypeScale.title)
                Spacer()
                Text(model.projectName).foregroundStyle(FlightDeck.muted)
            }
            if draft.creating && !reviewing {
                HStack {
                    Text(verbatim: draft.name + "/")
                    TextField("Filename.md", text: $draft.path).focused($filename)
                        .accessibilityLabel("Note path")
                }
            } else {
                Text(verbatim: draft.target).textSelection(.enabled).font(FlightDeck.TypeScale.heading)
            }
            if reviewing {
                let comparison = NoteComparison(draft.original, draft.content)
                HStack(spacing: 12) {
                    if !draft.creating {
                        panel("Current", lines: comparison.current, marks: comparison.removed, removing: true)
                    }
                    panel(draft.creating ? "New note" : "Proposed", lines: comparison.proposed,
                          marks: draft.creating ? [] : comparison.added, removing: false)
                }
            } else {
                TextEditor(text: $draft.content)
                    .font(FlightDeck.TypeScale.code).scrollContentBackground(.hidden)
                    .padding(10).background(FlightDeck.field, in: RoundedRectangle(cornerRadius: 8))
                    .accessibilityLabel("Note text")
            }
            if let message = failure ?? draft.problem {
                Text(message).foregroundStyle(failure == nil ? FlightDeck.muted : FlightDeck.warning)
                    .fixedSize(horizontal: false, vertical: true)
            } else {
                Text(reviewing ? "Saving writes to this collection. Matching stays off for the new version." :
                        "Review your changes before writing to the collection.")
                    .foregroundStyle(FlightDeck.muted)
            }
            HStack {
                Button("Cancel") {
                    if draft.content == draft.original { dismiss() } else { discard = true }
                }.keyboardShortcut(.cancelAction)
                Button("Copy draft") { _ = copyDraft() }
                Spacer()
                if processing { ProgressView().controlSize(.small) }
                if reviewing {
                    Button("Back to edit") { reviewing = false; failure = nil }
                    if compareLatest && draft.selector != nil {
                        Button("Copy draft and reload") {
                            if copyDraft() { dismiss() }
                        }
                    } else if compareLatest {
                        Button("Compare latest", action: compare)
                    } else {
                        Button(draft.creating ? "Create note" : "Apply changes", action: apply)
                            .buttonStyle(.borderedProminent).disabled(draft.problem != nil)
                    }
                } else {
                    Button("Review", action: review)
                        .buttonStyle(.borderedProminent).disabled(draft.problem != nil)
                }
            }
        }
        .padding(20).frame(width: min(810, (NSScreen.main?.visibleFrame.width ?? 920) - 100),
                           height: min(540, (NSScreen.main?.visibleFrame.height ?? 700) - 140))
        .foregroundStyle(FlightDeck.text).background(FlightDeck.background)
        .disabled(processing).interactiveDismissDisabled()
        .onAppear { filename = draft.creating }
        .alert("Discard this draft?", isPresented: $discard) {
            Button("Keep editing", role: .cancel) {}
            Button("Discard", role: .destructive) { dismiss() }
        } message: { Text("No changes have been written to the note.") }
    }

    private func panel(_ title: String, lines: [String], marks: Set<Int>, removing: Bool) -> some View {
        let color = removing ? FlightDeck.removedBackground : FlightDeck.addedBackground
        return VStack(alignment: .leading, spacing: 8) {
            Text(title).font(FlightDeck.TypeScale.label)
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(lines.indices, id: \.self) { i in
                        HStack(alignment: .top, spacing: 6) {
                            Text(marks.contains(i) ? (removing ? "−" : "+") : " ")
                                .foregroundStyle(removing ? FlightDeck.error : FlightDeck.success)
                            Text(verbatim: lines[i]).textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .font(FlightDeck.TypeScale.code).padding(.horizontal, 8).padding(.vertical, 2)
                        .background(marks.contains(i) ? color : .clear)
                    }
                }.padding(.vertical, 10)
            }.frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: 8))
        }
    }

    private func copyDraft() -> Bool {
        NSPasteboard.general.clearContents()
        return NSPasteboard.general.setString(draft.content, forType: .string)
    }

    private func review() {
        guard draft.problem == nil else { return }
        draft.content = draft.replacement
        failure = nil
        reviewing = true
    }

    private func execute(_ action: @escaping (ProjectNotes) async throws -> Void) {
        guard !processing, model.activeChat == chat, model.workspace === workspace,
              !model.busy, !model.generating, !model.paused, model.review.access != .readOnly else {
            failure = "Return to the original project and check file access."
            return
        }
        failure = nil
        processing = true
        Task { @MainActor in
            defer { processing = false }
            do { try await action(workspace.projectNotes(in: chat.id)) }
            catch { failure = error.localizedDescription }
        }
    }

    private func apply() {
        guard reviewing, draft.problem == nil, !compareLatest else { return }
        execute { reader in
            let result: ProjectNotes.Saved
            do {
                result = try await reader.apply(directory: draft.directory, name: draft.name,
                    path: draft.path, revision: draft.revision, selector: draft.selector, content: draft.content)
            } catch {
                compareLatest = !draft.creating
                throw error
            }
            saved(result.path)
            dismiss()
        }
    }

    private func compare() {
        // Never reinterpret a section index after another writer reordered the note.
        guard draft.selector == nil, !draft.creating else { return }
        execute { reader in
            let current = try await reader.outline(draft.name, path: draft.path)
            let text = try await NotePreview.contents(reader, name: draft.name, path: draft.path,
                                                      revision: current.revision)
            draft.original = text
            draft.revision = current.revision
            compareLatest = false
            failure = "Current shows the latest file. Check both versions before replacing it."
        }
    }
}
