import SwiftUI
import RexyClient

struct LibraryThumbnail: View {
    @EnvironmentObject private var model: DesktopModel
    let item: LibraryItem
    let origin: SidebarChat?
    @State private var bitmap: NSImage?

    var body: some View {
        Group {
            if let bitmap {
                Image(nsImage: bitmap).resizable().scaledToFit()
            } else if item.kind == .image || item.kind == .diagram {
                Image(systemName: item.kind.symbol).font(FlightDeck.TypeScale.title)
            } else {
                Text(verbatim: String(item.text.prefix(120))).font(FlightDeck.TypeScale.caption)
                    .lineLimit(4).padding(6)
            }
        }
        .task(id: item.page?.revision ?? item.id) {
            // Avoid starting an image helper for every cell crossed in a fast scroll.
            guard item.kind == .image || item.kind == .diagram else { return }
            do { try await Task.sleep(for: .milliseconds(80)) } catch { return }
            #if canImport(MermaidRender)
            if let diagram = item.diagram, let drawing = await MermaidPreview.shared.drawing(diagram) {
                bitmap = NSImage(cgImage: drawing.thumbnail, size: .zero)
            }
            #endif
            if let data = try? await model.libraryImage(item, origin: origin) {
                bitmap = Annotation(tabID: UUID(), image: data, label: item.name).previewImage
            }
        }
    }
}

struct LibraryDetail: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    let item: LibraryItem
    let origin: SidebarChat?
    let stagedFile: FileSnapshot?
    private var staged: Bool { stagedFile != nil }
    let selecting: Bool
    let destination: SidebarChat?
    let onSave: (LibraryItem) -> Void
    let onDelete: () -> Void
    let onStage: (FileSnapshot) -> Void
    let onAttach: (FileSnapshot) -> Void
    var leave: (() -> Void)?
    var navigation: PageNavigation?
    var edit: (() -> Void)?
    var manage: ((LibraryChange.Action) -> Void)?
    var inBase = false
    var choosing = false
    var passage: LibraryPassage?
    var closePassage: () -> Void = {}
    var openPage: ((UUID) -> Void)? = nil
    @State private var file: FileSnapshot?
    @State private var image: String?
    @State private var error: String?
    @State private var saving = false
    @State private var deleting = false
    @State private var copied = false
    @State private var bitmap: NSImage?
    @State private var document: ReplyDocument?
    @AppStorage("desktop.bodySize") private var size = FlightDeck.TypeScale.Conversation.defaultSize
    private var fonts: FlightDeck.TypeScale.Conversation { .init(size: size) }

    private var itemMenu: some View {
        Menu {
            if let manage, !choosing {
                ForEach(LibraryChange.Action.choices(for: item, inBase: inBase), id: \.self) { action in
                    if action == .delete { Divider() }
                    Button(action.rawValue + "…", role: action == .delete ? .destructive : nil) { manage(action) }
                }
                Divider()
            }
            if let page = item.page {
                Button("Show in Finder") {
                    if let store = try? model.libraryStore() {
                        NSWorkspace.shared.activateFileViewerSelecting([store.pages.appendingPathComponent(page.filename)])
                    }
                }
                if let link = item.pageLink { Button("Copy Markdown link") { copy(link) } }
            }
            Button("Copy reference") { copy(item.locator) }
            if item.kind != .image { Button("Copy text") { copy(item.text) } }
            Button("Export…") { export() }.disabled(file == nil && (item.page == nil || item.kind == .image))
            if item.saved != nil && manage == nil {
                Divider()
                Button(item.isNote ? "Delete note…" : "Delete saved copy…", role: .destructive) { deleting = true }
            }
        } label: {
            Image(systemName: "ellipsis")
                .frame(width: FlightDeck.Control.regular, height: FlightDeck.Control.regular)
        }
        .fixedSize()
        .accessibilityLabel("Library item actions")
        .help("More actions")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            VStack(alignment: .leading, spacing: FlightDeck.Spacing.tight) {
                if let navigation { navigation.path }
                HStack(spacing: FlightDeck.Spacing.row) {
                    if navigation != nil {
                        Text(verbatim: item.name).font(FlightDeck.TypeScale.title)
                            .lineLimit(2).help(item.name)
                    } else {
                        Label(item.name, systemImage: item.kind.symbol)
                            .font(FlightDeck.TypeScale.title).lineLimit(2).truncationMode(.middle)
                    }
                    Spacer(minLength: 0)
                    PageToolbar {
                        if let navigation {
                            navigation
                        } else if let edit, !choosing, item.saved != nil && item.kind != .image {
                            Button(action: edit) { PageTool("Edit", "pencil", active: true) }
                                .disabled(selecting)
                        }
                        if item.saved == nil && !choosing {
                            Button { saving = true } label: { Image(systemName: "bookmark") }
                                .iconControl("Save a copy to Library").disabled(file == nil)
                        }
                        itemMenu
                    }
                }
                if let navigation { navigation.relations }
            }.buttonStyle(ControlStyle(size: .compact))
            if navigation == nil || !item.isNote || item.page?.description.isEmpty == false || copied {
                HStack {
                    if navigation != nil && item.isNote {
                        if let description = item.page?.description, !description.isEmpty {
                            Text(verbatim: description).lineLimit(2)
                        }
                    } else {
                        Text(item.isNote ? "On this Mac" : item.saved == nil ? "Linked" : "Saved copy").foregroundStyle(FlightDeck.muted)
                        Text("·")
                        if item.isNote {
                            Text(item.project == "No project" ? "Library note" : item.project + " · Library note")
                        } else if item.isToolCopy {
                            Text(verbatim: item.sourceKind.rawValue + " · " + item.project)
                        } else if item.origin.hasPrefix("import/") {
                            Text(item.kind == .image ? "Imported image" : "Imported text")
                        } else if origin != nil {
                            Button {
                                if let leave { leave() } else { dismiss() }
                                model.revealLibrarySource(item)
                            } label: {
                                Label(item.conversation, systemImage: "arrow.up.forward").lineLimit(1)
                            }.buttonStyle(ControlStyle()).foregroundStyle(FlightDeck.inlineCode)
                                .help("Open original message")
                        } else {
                            Text("Original chat unavailable").foregroundStyle(FlightDeck.muted)
                        }
                    }
                    Spacer()
                    if copied { Text("Copied").foregroundStyle(FlightDeck.success) }
                }.font(FlightDeck.TypeScale.secondary)
            }
            Hairline()
            if let error { Text(error).foregroundStyle(FlightDeck.error) }
            if let passage, passage.citation.identifies(item) {
                LibraryPassageView(item: item, passage: passage, done: closePassage)
            } else if item.kind != .image && item.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                EmptyPane(title: "Empty note", icon: "doc.text",
                    detail: choosing ? "This note has no text yet." : "Choose Edit to write in this note.").centered
            } else if let file {
                if let bitmap {
                    Image(nsImage: bitmap).resizable().scaledToFit()
                        .frame(maxWidth: .infinity, maxHeight: .infinity).accessibilityLabel(item.name)
                    if !item.text.isEmpty {
                        Text(verbatim: item.text).textSelection(.enabled).font(FlightDeck.TypeScale.interface)
                    }
                } else if let navigation, item.kind == .document, !choosing, let openPage {
                    PageContent(source: item.text, fonts: fonts, tree: navigation.tree, place: navigation.place,
                                open: openPage,
                                toggle: selecting ? nil : toggleTask)
                } else {
                    ScrollView {
                        if let document, file.options.count <= 1 || leave != nil {
                            PageReadingBody(document: document, fonts: fonts, openPage: openPage)
                        } else {
                            Text(verbatim: leave == nil ? file.preview : item.text)
                                .font(item.kind == .code ? FlightDeck.TypeScale.code : FlightDeck.TypeScale.interface)
                                .frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled)
                        }
                    }.frame(maxWidth: .infinity, maxHeight: .infinity).id(file.selected)
                }
                if !choosing && file.options.count > 1 {
                    Picker("Attach only", selection: Binding(get: { file.selected }, set: { self.file?.selected = $0 })) {
                        ForEach(file.options.indices, id: \.self) { i in Text(file.options[i].title).tag(i) }
                    }.disabled(staged)
                }
                if !choosing {
                    HStack {
                        Button { onStage(file) } label: {
                            Label(staged ? "Selected" : "Select", systemImage: staged ? "checkmark.circle.fill" : "circle")
                        }.buttonStyle(ControlStyle()).help("Select several items to add together")
                        Spacer()
                        if !selecting {
                            if leave != nil && (navigation == nil || file.options.count > 1) {
                                Button(file.options.count > 1 ? "Ask about this part" : "Ask Rexy") {
                                    model.askAboutSnapshot(file)
                                }.buttonStyle(ControlStyle()).disabled(model.disconnected || model.localDraft)
                            }
                            Button("Add to draft") { onAttach(file) }.buttonStyle(.borderedProminent)
                        }
                    }.disabled(destination == nil || model.busy || model.editingWebNote)
                }
            } else {
                Spacer()
                if error == nil { ProgressView().frame(maxWidth: .infinity) }
                Spacer()
            }
        }
        .padding(20).frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(FlightDeck.field)
        .sheet(isPresented: $saving) { SaveLibraryItem(item: item, image: image, saved: onSave) }
        .alert(item.isNote ? "Delete note?" : "Delete saved copy?", isPresented: $deleting) {
            Button("Cancel", role: .cancel) {}
            Button("Delete", role: .destructive, action: onDelete)
        } message: { Text(item.isNote ? "This permanently deletes this note from Library and all knowledge bases." : "This permanently deletes the Library copy. The original stays unchanged.") }
        .task(id: item.page?.revision ?? item.id) {
            do {
                guard item.kind == .image || !item.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
                let snapshot: FileSnapshot
                if let stagedFile {
                    snapshot = stagedFile
                    image = stagedFile.fixed?.image
                } else {
                    image = try await model.libraryImage(item, origin: origin)
                    snapshot = try item.snapshot(image: image)
                }
                if item.kind == .image {
                    guard let preview = snapshot.fixed?.previewImage else { throw ClientError("Image preview unavailable.") }
                    bitmap = preview
                }
                file = snapshot
                if navigation != nil && item.kind == .document && !choosing { return }
                if item.page != nil && item.kind == .document || item.isNote || [.reply, .section, .diagram].contains(item.kind) {
                    document = ReplyDocument(text: item.text, fonts: fonts, project: nil, pageLinks: navigation != nil)
                }
            } catch { self.error = error.localizedDescription }
        }
    }

    private func toggleTask(_ edit: PageEdit) {
        do {
            let store = try model.libraryStore()
            guard try store.recovery(item) == nil else {
                error = "Open Edit to review the recovered changes first."
                return
            }
            let updated = (item.text as NSString).replacingCharacters(in: edit.range, with: edit.text)
            onSave(try store.update(item, title: item.name, text: updated))
            error = nil
        } catch { self.error = error.localizedDescription }
    }

    private func copy(_ text: String) {
        NSPasteboard.general.clearContents()
        copied = NSPasteboard.general.setString(text, forType: .string)
    }

    private func export() {
        let panel = NSSavePanel()
        var data = Data(item.text.utf8)
        var suffix = item.kind == .code || item.kind == .document ? ".txt" : ".md"
        if let page = item.page, item.kind != .image {
            do {
                let store = try model.libraryStore()
                guard store.entry(item.digest)?.page == page else {
                    throw ClientError("This page changed. Refresh Library before exporting.")
                }
                data = try LibraryStore.read(store.pages.appendingPathComponent(page.filename))
                guard try MarkdownPage(data).revision == page.revision else {
                    throw ClientError("This page changed during export.")
                }
                suffix = ".md"
            } catch {
                self.error = error.localizedDescription
                return
            }
        }
        if let image, let comma = image.firstIndex(of: ",") {
            guard let bytes = Data(base64Encoded: String(image[image.index(after: comma)...])) else {
                error = "Image data unavailable."
                return
            }
            data = bytes
            suffix = image.hasPrefix("data:image/jpeg") ? ".jpg" : image.hasPrefix("data:image/webp") ? ".webp" : ".png"
        }
        let name = item.name.replacingOccurrences(of: "/", with: "-")
        panel.nameFieldStringValue = name.lowercased().hasSuffix(suffix) ? name : name + suffix
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do { try data.write(to: url, options: .atomic) }
        catch { self.error = error.localizedDescription }
    }
}

struct PageReadingBody: View {
    @EnvironmentObject private var model: DesktopModel
    let document: ReplyDocument
    let fonts: FlightDeck.TypeScale.Conversation
    let openPage: ((UUID) -> Void)?

    var body: some View {
        VStack(alignment: .leading, spacing: fonts.size) {
            ReplyBlocks(document: document, fonts: fonts, model: model,
                        sequence: 0, allowReview: false, reading: true, library: true, openPage: openPage)
                .equatable()
        }
        .textSelection(.enabled).font(fonts.body).lineSpacing(fonts.lineSpacing)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
