import SwiftUI

struct LibraryEditor: View {
    @EnvironmentObject private var model: DesktopModel
    @State var item: LibraryItem
    let store: LibraryStore
    let saved: (LibraryItem) -> Void
    let done: () -> Void
    @State private var title = ""
    @State private var text = ""
    @State private var failure: String?
    @State private var ready = false
    @State private var discard = false
    @State private var pending: Task<Void, Never>?
    @FocusState private var focused: Bool
    @FocusState private var naming: Bool

    private var dirty: Bool { ready && (item.name != title.trimmingCharacters(in: .whitespacesAndNewlines) || !item.text.utf8.elementsEqual(text.utf8)) }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                TextField("Title", text: $title).focused($naming).textFieldStyle(.plain).font(FlightDeck.TypeScale.title)
                Text(dirty ? "Unsaved" : "Saved").foregroundStyle(FlightDeck.muted)
                Button("Done") {
                    if save() { done() }
                }.keyboardShortcut("s", modifiers: .command)
            }
            Hairline()
            TextEditor(text: $text)
                .font(item.kind == .code ? FlightDeck.TypeScale.code : FlightDeck.TypeScale.interface)
                .lineSpacing(5).scrollContentBackground(.hidden).focused($focused)
                .accessibilityLabel("Document text")
            if let failure {
                HStack {
                    Text(failure).foregroundStyle(FlightDeck.warning)
                    Spacer()
                    Button("Discard…") { discard = true }
                    Button("Save a copy") { saveCopy() }.disabled(text.utf8.count > FileSnapshot.textLimit)
                }
            }
        }.padding(24).frame(maxWidth: 860)
            .onAppear {
                title = item.name
                text = item.text
                ready = true
                if item.name == "Untitled" && item.text.isEmpty { naming = true }
                else { focused = true }
            }
            .onChange(of: title) { schedule() }
            .onChange(of: text) { schedule() }
            .onDisappear {
                pending?.cancel()
                model.libraryEditing = false
            }
            .alert("Discard unsaved edits?", isPresented: $discard) {
                Button("Cancel", role: .cancel) {}
                Button("Discard", role: .destructive, action: done)
            }
    }

    private func schedule() {
        pending?.cancel()
        model.libraryEditing = dirty
        guard dirty else { failure = nil; return }
        pending = Task {
            try? await Task.sleep(for: .milliseconds(350))
            if !Task.isCancelled { _ = save() }
        }
    }

    private func save() -> Bool {
        guard dirty else { return true }
        do {
            item = try store.update(item, title: title, text: text)
            failure = nil
            model.libraryEditing = false
            saved(item)
            return true
        } catch {
            failure = error.localizedDescription
            return false
        }
    }

    private func saveCopy() {
        guard text.utf8.count <= FileSnapshot.textLimit else { return }
        pending?.cancel()
        do {
            let copy = LibraryItem.note(String((title.isEmpty ? "Untitled" : title).prefix(95)) + " copy", text: text)
            saved(try store.save(copy, image: nil))
            done()
        } catch { failure = error.localizedDescription }
    }
}
