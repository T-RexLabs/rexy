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

    private func hasSource(_ pin: Annotation) -> Bool {
        guard let id = pin.surfaceID else { return true }
        guard let tab = tabs.items.first(where: { $0.id == pin.tabID }) else { return false }
        switch tab.content {
        case .browser(let browser): return browser.surfaceID == id
        case .app: return tabs.appWindow.surfaceID == id
        default: return false
        }
    }

    private func row(_ pin: Annotation, number: Int) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("\(number) · \(pin.label)").font(.headline).foregroundStyle(FlightDeck.accent)
                Spacer()
                if let tab = model.tabs.items.first(where: { $0.id == pin.tabID }) {
                    Button("Open tab") {
                        if case .app = tab.content, pin.surfaceID == model.tabs.appWindow.surfaceID,
                           model.tabs.appWindow.frozen {
                            model.tabs.appWindow.annotate()
                        }
                        model.tabs.select(tab)
                    }
                }
                Button("Edit") { model.editor = pin }
                Button { model.remove(pin) } label: { Image(systemName: "trash") }
                    .help("Remove from draft")
            }
            if !hasSource(pin) {
                Label("Saved snapshot · original view changed or closed", systemImage: "clock")
                    .font(.caption).foregroundStyle(FlightDeck.muted)
            }
            if !pin.note.isEmpty { Text(verbatim: pin.note).textSelection(.enabled) }
            Text(verbatim: pin.context).font(.callout.monospaced())
                .foregroundStyle(FlightDeck.muted).textSelection(.enabled)
            if let value = pin.selection, value.offset != .zero {
                Label("Proposed move \(value.delta) \(value.unit.rawValue)", systemImage: "arrow.up.and.down.and.arrow.left.and.right")
                    .foregroundStyle(FlightDeck.working)
            }
        }
        .disabled(model.sending)
        .padding(16)
        .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
    }
}

struct AnnotationEditor: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    @State var annotation: Annotation
    @FocusState private var focused: Bool

    private var projectedBytes: Int {
        var notes = model.annotations
        if let index = notes.firstIndex(where: { $0.id == annotation.id }) {
            notes[index] = annotation
        } else {
            notes.append(annotation)
        }
        return Annotation.message(model.draft, with: notes).trimmingCharacters(in: .whitespacesAndNewlines).utf8.count
    }

    var body: some View {
        let saved = model.annotations.contains { $0.id == annotation.id }
        VStack(alignment: .leading, spacing: 16) {
            Label("Annotate \(annotation.label)", systemImage: "bubble.left")
                .font(.title2.bold()).foregroundStyle(FlightDeck.accent)
            if let encoded = annotation.image, let comma = encoded.firstIndex(of: ","),
               let bytes = Data(base64Encoded: String(encoded[encoded.index(after: comma)...])),
               let image = NSImage(data: bytes) {
                Image(nsImage: image).resizable().scaledToFit().frame(maxHeight: 140)
                    .accessibilityLabel(annotation.label)
            } else {
                ScrollView {
                    Text(annotation.context).font(.body.monospaced()).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .foregroundStyle(FlightDeck.muted)
                }.frame(maxHeight: 128)
            }
            if annotation.localLabel != nil && annotation.selection != nil {
                Toggle("Include this label in the message", isOn: $annotation.includeLabel)
            }
            TextField("What should change?", text: $annotation.note, axis: .vertical)
                .lineLimit(4...9)
                .textFieldStyle(.plain)
                .focused($focused)
                .padding(12)
                .background(FlightDeck.background, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
            let draftBytes = projectedBytes
            if draftBytes > 4096 {
                Text("This draft is \(draftBytes - 4096) bytes over the send limit. You can save the note and shorten it later.")
                    .foregroundStyle(FlightDeck.warning)
                    .font(.callout)
            }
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
