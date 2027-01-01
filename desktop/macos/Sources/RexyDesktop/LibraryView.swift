import SwiftUI
import RexyClient

struct SaveLibraryItem: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    let item: LibraryItem
    let image: String?
    var fromReply = false
    var showSelection = false
    @State private var thumbnail: NSImage?
    let saved: (LibraryItem) -> Void
    @State private var filing: LibraryFiling?
    @State private var writing = false

    private var canSave: Bool {
        if fromReply {
            guard let filing else { return false }
            if filing.append { return filing.target != nil && !model.libraryEditing }
            if let existing = filing.existing {
                return filing.groups.contains { $0.id == filing.base && !$0.contains(existing) }
            }
        }
        return !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty &&
            name.count <= 100 && !name.contains(where: \.isNewline)
    }
    @State private var name = ""
    @State private var sections = [LibraryPassages.Passage]()
    @State private var section: Int?

    private var selected: LibraryItem {
        guard let section, sections.indices.contains(section) else { return item }
        let passage = sections[section]
        return LibraryItem(origin: item.origin, sequence: item.sequence, part: section, kind: .section,
                           project: item.project, conversation: item.conversation,
                           name: String(passage.name.prefix(100)), text: passage.text, projectID: item.projectID, projectHint: item.projectHint)
    }
    @State private var error: String?
    @FocusState private var focused: Bool

    var body: some View {
        saveBody
    }

    private var saveBody: some View {
        VStack(alignment: .leading, spacing: FlightDeck.Spacing.panel) {
            Label("Save to Library", systemImage: "bookmark").font(FlightDeck.TypeScale.title)
            if !sections.isEmpty {
                Picker("Save", selection: $section) {
                    Text("Entire reply").tag(Int?.none)
                    ForEach(sections.indices, id: \.self) { i in
                        Text(verbatim: sections[i].name).tag(Optional(i))
                    }
                }.onChange(of: section) { name = selected.name; error = nil }
            }
            if fromReply {
                FilingDestination(item: selected, filing: $filing, error: $error)
            }
            if filing?.append == true {
                Text("Adds this content to the end of the page.").foregroundStyle(FlightDeck.muted)
            } else if filing?.existing == nil {
                TextField("Name", text: $name).focused($focused)
                Text("This copy stays on this Mac even if you delete the conversation.")
                    .foregroundStyle(FlightDeck.muted).fixedSize(horizontal: false, vertical: true)
            }
            if showSelection, let image {
                Group {
                    if let thumbnail {
                        Image(nsImage: thumbnail).resizable().scaledToFit()
                            .accessibilityLabel("Selected image")
                    } else { ProgressView() }
                }
                .frame(maxWidth: .infinity).frame(height: 116)
                .task {
                    guard let comma = image.firstIndex(of: ",") else { return }
                    let preview = await Task.detached {
                        Data(base64Encoded: String(image[image.index(after: comma)...])).flatMap(ReplyImage.thumbnail)
                    }.value
                    if let preview { thumbnail = NSImage(cgImage: preview, size: .zero) }
                }
            }
            if item.isToolCopy || (showSelection && !item.text.isEmpty) {
                Text(image == nil ? "Selected text" : "Image note").font(FlightDeck.TypeScale.label)
                ScrollView {
                    Text(verbatim: item.text).font(FlightDeck.TypeScale.code).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }.frame(maxHeight: 150)
            }
            if model.hasProject && item.kind != .image && item.origin == model.activeChat?.reference {
                Button("Save to Project Notes…") {
                    model.noteReply = selected.text
                    dismiss()
                    model.runCommand(.projectNotes)
                }
                    .disabled(!DesktopCommand.projectNotes.info(model).enabled)
            }
            if filing?.append == true && model.libraryEditing {
                Text("Finish editing the page first.").foregroundStyle(FlightDeck.warning)
            }
            if let error { Text(error).foregroundStyle(FlightDeck.error) }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button(filing?.append == true ? "Append" : "Save") {
                    var copy = selected
                    copy.name = name.trimmingCharacters(in: .whitespacesAndNewlines)
                    writing = true
                    let span = DesktopTelemetry.begin(.librarySave)
                    Task {
                        defer { writing = false }
                        do {
                            let store = try model.libraryStore()
                            if let filing {
                                let result = try await Task.detached { [copy] in try filing.file(copy, in: store, image: image) }.value
                                model.libraryReceipt = LibraryReceipt(reply: item.reference, item: result,
                                                                      base: filing.base, appended: filing.append)
                                model.libraryRevision = UUID()
                                if !model.showingLibrary, filing.base != nil { model.refreshKnowledge() }
                                saved(result)
                            } else if !fromReply {
                                saved(try store.save(copy, image: image))
                            }
                            span?.finish()
                            dismiss()
                        } catch {
                            span?.finish(failed: true)
                            self.error = error.localizedDescription
                        }
                    }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(!canSave)
            }
        }
        .disabled(writing).interactiveDismissDisabled(writing)
        .padding(FlightDeck.Spacing.section).frame(width: 410).background(FlightDeck.field)
        .onAppear {
            if item.kind == .reply { sections = LibraryPassages(item.text).sections }
            name = item.name
            focused = true
        }
    }
}

extension DesktopModel {
    func libraryImage(_ item: LibraryItem, origin: SidebarChat?) async throws -> String? {
        guard item.kind == .image else { return nil }
        if item.saved != nil {
            let store = try libraryStore()
            return try await Task.detached { try store.image(item) }.value
        }
        guard let origin, origin.reference == item.origin else { throw ClientError("Original chat unavailable.") }
        return try await storedImage(origin, sequence: item.sequence, index: item.part)
    }
}
