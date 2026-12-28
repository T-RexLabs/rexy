import RexyClient
import SwiftUI

struct ChangesPane: View {
    @EnvironmentObject private var model: DesktopModel
    @Bindable var tabs: WorkspaceTabs

    var body: some View {
        @Bindable var review = model.review
        VStack(spacing: 0) {
            HStack {
                if let patch = tabs.patch {
                    Text(patch.lastPathComponent).font(.headline).lineLimit(1)
                } else {
                    Picker("Changes", selection: $review.section) {
                        Text("Notes · \(model.annotations.count)").tag(ReviewModel.Section.notes)
                        Text("Proposals · \(review.pending)").tag(ReviewModel.Section.edits)
                    }
                    .labelsHidden()
                    .pickerStyle(.segmented)
                    .frame(maxWidth: 288)
                }
                Spacer()
                if tabs.patch != nil {
                    Button("Back") { tabs.patch = nil }
                } else {
                    Button("Open Diff…") {
                        let panel = NSOpenPanel()
                        panel.directoryURL = model.root
                        panel.message = "Choose a unified diff or patch to review locally."
                        if panel.runModal() == .OK { tabs.patch = panel.url }
                    }
                }
            }
            .padding(.horizontal, 16)
            .frame(height: 48)
            Divider()
            if let patch = tabs.patch {
                TextPreview(file: patch, diff: true)
            } else if review.section == .edits {
                DiffReview(review: review)
            } else if model.annotations.isEmpty {
                ContentUnavailableView("No draft changes", systemImage: "arrow.triangle.branch",
                    description: Text("Attach a note from a browser or Mac control, or open a diff for read-only review."))
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 16) {
                        ForEach(Array(model.annotations.enumerated()), id: \.element.id) { index, pin in
                            row(pin, number: index + 1)
                        }
                    }
                    .padding(18)
                }
                Divider()
                HStack {
                    Label("Approval required", systemImage: "shield").foregroundStyle(FlightDeck.muted)
                    Spacer()
                    Button("Propose changes…") { model.proposing = true }
                        .buttonStyle(.borderedProminent)
                        .disabled(model.sending || review.deciding || model.sessionID == nil)
                }
                .padding(12)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func row(_ pin: Annotation, number: Int) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("\(number) · \(pin.label)").font(.headline).foregroundStyle(FlightDeck.accent)
                Spacer()
                if let tab = model.tabs.items.first(where: { $0.id == pin.tabID }) {
                    Button("Open tab") { model.tabs.select(tab) }
                }
                Button("Edit") { model.editor = pin }
                Button { model.remove(pin) } label: { Image(systemName: "trash") }
                    .help("Remove from draft")
            }
            Text(pin.context).font(.body.monospaced()).textSelection(.enabled)
            if let value = pin.selection, value.offset != .zero {
                Label("Proposed move \(value.delta) \(value.unit.rawValue)", systemImage: "arrow.up.and.down.and.arrow.left.and.right")
                    .foregroundStyle(FlightDeck.working)
            }
            if !pin.note.isEmpty { Text(pin.note).textSelection(.enabled) }
        }
        .disabled(model.sending)
        .padding(16)
        .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: 12))
    }
}

struct AnnotationEditor: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    @State var annotation: Annotation
    @FocusState private var focused: Bool

    var body: some View {
        let saved = model.annotations.contains { $0.id == annotation.id }
        VStack(alignment: .leading, spacing: 16) {
            Label("Annotate \(annotation.label)", systemImage: "bubble.left")
                .font(.title2.bold()).foregroundStyle(FlightDeck.accent)
            Text(annotation.context).font(.body.monospaced()).textSelection(.enabled)
                .foregroundStyle(FlightDeck.muted)
            TextField("What should change?", text: $annotation.note, axis: .vertical)
                .lineLimit(4...9)
                .textFieldStyle(.plain)
                .focused($focused)
                .padding(12)
                .background(FlightDeck.background, in: RoundedRectangle(cornerRadius: 10))
            if model.sessionID == nil {
                Text("Open a project before attaching notes to a conversation.")
                    .foregroundStyle(FlightDeck.warning)
            }
            HStack {
                if saved {
                    Button("Remove", role: .destructive) {
                        model.remove(annotation)
                        dismiss()
                    }
                    .disabled(model.sending || model.connecting)
                }
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Spacer()
                Button(saved ? "Save note" : "Attach to chat") {
                    model.attach(annotation)
                    dismiss()
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.return, modifiers: .command)
                .disabled(model.sessionID == nil || model.sending || model.connecting)
            }
        }
        .padding(22)
        .frame(width: 440)
        .background(FlightDeck.field)
        .onAppear { focused = true }
    }
}
