import SwiftUI
import RexyClient

/// These are excerpts of user messages, never paths or permission to reopen a file.
struct SharedExcerpt: Identifiable {
    let id: String
    let name: String
    let text: String
    let sequence: Int64

    static func parse(_ message: String, sequence: Int64) -> [Self] {
        let prefix = "Attached file: "
        guard message.contains(prefix) else { return [] }
        var result = [Self]()
        var name: String?
        var lines = [String]()
        var boundary = true
        for line in message.components(separatedBy: "\n") {
            if let title = name {
                if line == "[End of attachment]" {
                    guard !lines.isEmpty else { return [] }
                    result.append(Self(id: "\(sequence)-\(result.count)", name: title,
                                       text: lines.joined(separator: "\n"), sequence: sequence))
                    name = nil
                    lines = []
                } else {
                    guard !line.hasPrefix(prefix) else { return [] }
                    lines.append(line)
                }
            } else if boundary && line.hasPrefix(prefix) {
                name = String(line.dropFirst(prefix.count))
            } else if line == "[End of attachment]" { return [] }
            boundary = line.isEmpty
        }
        return name == nil ? result : []
    }

    var snapshot: FileSnapshot {
        var pin = Annotation(tabID: UUID(), control: "Attached file: \(name)\n\(text)\n[End of attachment]")
        pin.localLabel = name
        return FileSnapshot(name, kind: "Shared text", fixed: pin)
    }
}

private struct SentImage: Identifiable {
    let id: String
    let name: String
    let sequence: Int64
    let index: Int
    let data: String?
}

private struct RecoveredImage<Actions: View>: View {
    @EnvironmentObject private var model: DesktopModel
    let photo: SentImage
    @ViewBuilder let actions: (FileSnapshot?) -> Actions
    @State private var restored: String?
    @State private var unavailable = false

    var body: some View {
        Group {
            if let data = photo.data ?? restored {
                let pin = Annotation(tabID: UUID(), image: data, label: photo.name)
                if let image = pin.previewImage {
                    Image(nsImage: image).resizable().scaledToFit().frame(maxHeight: 360)
                        .accessibilityLabel(photo.name)
                }
                actions(FileSnapshot(photo.name, kind: "Image", fixed: pin))
            } else if unavailable {
                Text("Preview unavailable. Choose the original image to attach it again.")
                actions(nil)
            } else {
                ProgressView().controlSize(.small)
            }
        }
        .task(id: model.activeChat) {
            restored = nil
            unavailable = false
            guard photo.data == nil, let chat = model.activeChat else { return }
            do {
                let value = try await model.storedImage(chat, sequence: photo.sequence, index: photo.index)
                if !Task.isCancelled { restored = value }
            } catch {
                if !Task.isCancelled { unavailable = true }
            }
        }
    }
}

struct ChatAttachmentsPane: View {
    @EnvironmentObject private var model: DesktopModel
    private var query: String { model.tabs.attachmentQuery }
    @State private var ordinals: [Int64: Int] = [:]
    @State private var images: [SentImage] = []
    @State private var history: [SharedExcerpt] = []

    private func matches(_ name: String) -> Bool {
        query.isEmpty || name.localizedCaseInsensitiveContains(query)
    }

    var body: some View {
        @Bindable var tabs = model.tabs
        let draft = model.annotations.filter { matches(model.attachmentTitle($0)) }
        let photos = images.filter { matches($0.name) }
        let sent = history.filter { matches($0.name) }
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "magnifyingglass").foregroundStyle(FlightDeck.muted)
                TextField("Find by name", text: $tabs.attachmentQuery, prompt: Text("Find by name").foregroundColor(FlightDeck.muted))
                    .textFieldStyle(.plain)
                if !query.isEmpty {
                    Button { tabs.attachmentQuery = "" } label: { Image(systemName: "xmark.circle.fill") }.iconControl("Clear search")
                }
                if model.hasProject {
                    Button { model.runCommand(.files) } label: { Image(systemName: "folder") }
                        .iconControl("Project files")
                }
                Button { model.pickAttachments() } label: {
                    Label("Add files", systemImage: "plus")
                        .padding(.horizontal, FlightDeck.Spacing.small)
                        .frame(minHeight: FlightDeck.Control.row)
                        .contentShape(Rectangle())
                }
                    .buttonStyle(ControlStyle()).disabled(model.busy || model.fileImport != nil)
            }.padding(.horizontal, 16).frame(height: 48)
            Hairline()
            ScrollViewReader { reader in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 8) {
                        if model.fileImport != nil { ProgressView("Reading files…").controlSize(.small) }
                        if !tabs.pendingFiles.isEmpty {
                            heading("Needs attention", tabs.pendingFiles.count)
                            ForEach(tabs.pendingFiles) { item in
                                entry(item.id.uuidString, item.url.lastPathComponent, "exclamationmark.circle",
                                      item.snapshot == nil ? "Couldn’t read" : "Review") {
                                    ImportDecision(item: item)
                                }
                            }
                        }
                        if !draft.isEmpty {
                            heading("In draft", draft.count)
                            ForEach(draft) { pin in
                                entry(pin.id.uuidString, model.attachmentTitle(pin), pin.contextIcon, pin.contextType) {
                                    DraftFilePreview(pin: pin)
                                }
                            }
                        }
                        if !sent.isEmpty {
                            heading("Sent excerpts", sent.count)
                            ForEach(sent) { item in
                                entry(item.id, item.name, "doc.text", "Request \(ordinals[item.sequence] ?? 1)") {
                                    Text(verbatim: item.text).font(FlightDeck.TypeScale.code).textSelection(.enabled)
                                    actions(item.snapshot, sequence: item.sequence)
                                }
                            }
                        }
                        if !photos.isEmpty {
                            heading("Sent images", photos.count)
                            ForEach(photos) { photo in
                                entry(photo.id, photo.name, "photo", "Request \(ordinals[photo.sequence] ?? 1)") {
                                    RecoveredImage(photo: photo) { snapshot in
                                        actions(snapshot, sequence: photo.sequence)
                                    }
                                }
                            }
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading).padding(16)
                }
                .measureScrolling(.attachmentScroll)
                .overlay {
                    if draft.isEmpty && sent.isEmpty && photos.isEmpty && !model.hasUnresolvedFiles && model.fileImport == nil {
                        ContentUnavailableView(query.isEmpty ? "No attachments" : "No matching files",
                            systemImage: "paperclip", description: Text(query.isEmpty
                                ? "Drop files here to add them to your draft. Sent text excerpts stay available in this chat."
                                : "Try another filename."))
                            .multilineTextAlignment(.center)
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                            .allowsHitTesting(false)
                    }
                }
                .task(id: tabs.attachmentSelection) {
                    if let id = tabs.attachmentSelection {
                        await Task.yield()
                        if !Task.isCancelled { reader.scrollTo(id, anchor: .top) }
                    }
                }
            }
        }
        .background(FlightDeck.field)
        .dropDestination(for: URL.self) { urls, _ in model.prepareFiles(urls) }
        .task(id: model.transcript.messages.last?.sequence) { loadHistory() }
        .onChange(of: tabs.recentImages.first?.message) { loadHistory() }
    }

    private func loadHistory() {
        let span = DesktopTelemetry.begin(.attachments)
        defer { span?.end([.rows: history.count + images.count]) }
        var excerpts = [SharedExcerpt]()
        var photos = [SentImage]()
        let requests = model.transcript.messages.filter { $0.kind == "user" }
        ordinals = Dictionary(uniqueKeysWithValues: requests.enumerated().map { ($0.element.sequence, $0.offset + 1) })
        for event in requests.reversed() {
            guard let text = event.text, text.contains("Attached file: ") || text.contains("[Image #") else { continue }
            let visible = EarlierChat.visibleText(text, prior: model.previous)
            excerpts += SharedExcerpt.parse(visible, sequence: event.sequence)
            guard visible.contains("[Image #") else { continue }
            let batch = model.tabs.recentImages.first { $0.message == event.messageId }
            var number = 1
            for line in visible.components(separatedBy: "\n") where line.hasPrefix("[Image #\(number)]") {
                let image = batch?.images.dropFirst(number - 1).first
                photos.append(SentImage(id: "image-\(event.sequence)-\(number)",
                                        name: image?.label ?? "Image \(number)", sequence: event.sequence, index: number - 1, data: image?.image))
                number += 1
            }
        }
        history = excerpts
        images = photos
    }

    private func actions(_ snapshot: FileSnapshot?, sequence: Int64) -> some View {
        HStack {
            Button("Show message") {
                guard let chat = model.activeChat else { return }
                model.revealConversation()
                model.messageLocation = .init(session: chat.id, sequence: sequence, project: chat.url.path)
            }
            if let snapshot {
                Spacer()
                Button("Add to draft") {
                    guard let chat = model.activeChat else { return }
                    do {
                        try model.commitImport([snapshot], for: chat)
                        model.tabs.attachmentSelection = model.annotations.last?.id.uuidString
                    } catch { model.error = error.localizedDescription }
                }.disabled(model.busy)
            }
        }
    }

    private func heading(_ title: String, _ count: Int) -> some View {
        Text("\(title) · \(count)").font(FlightDeck.TypeScale.secondary.weight(.medium))
            .foregroundStyle(FlightDeck.muted).padding(.top, 6)
    }

    private func entry<Detail: View>(_ id: String, _ name: String, _ symbol: String, _ subtitle: String,
                                     @ViewBuilder detail: () -> Detail) -> some View {
        let selected = model.tabs.attachmentSelection == id
        return VStack(alignment: .leading, spacing: 0) {
            Button { model.tabs.attachmentSelection = selected ? nil : id } label: {
                HStack(spacing: 9) {
                    Image(systemName: symbol).frame(width: 20).foregroundStyle(selected ? FlightDeck.accent : FlightDeck.muted)
                    Text(verbatim: name).lineLimit(1).truncationMode(.middle).help(name)
                    Spacer(minLength: 0)
                    Text(subtitle).font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.muted)
                    Image(systemName: selected ? "chevron.down" : "chevron.right").imageScale(.small)
                }.padding(10).contentShape(Rectangle())
            }.buttonStyle(ControlStyle())
            if selected {
                Hairline()
                VStack(alignment: .leading, spacing: 12) { detail() }
                    .frame(maxWidth: .infinity, alignment: .leading).padding(12)
            }
        }
        .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row)).id(id)
    }
}

private struct ImportDecision: View {
    @EnvironmentObject private var model: DesktopModel
    @Bindable var item: PendingFile

    private func discard() {
        model.tabs.pendingFiles.removeAll { $0.id == item.id }
        model.tabs.attachmentSelection = model.tabs.pendingFiles.first?.id.uuidString
    }

    var body: some View {
        if let file = Binding($item.snapshot) {
            SnapshotPreview(file: file)
            let all = model.includingFiles([file.wrappedValue])
            let bytes = model.message(with: all).trimmingCharacters(in: .whitespacesAndNewlines).utf8.count
            if bytes > 4096 {
                Text("Shorten the excerpt or draft by \(bytes - 4096) bytes.").foregroundStyle(FlightDeck.warning)
            } else if let issue = item.issue {
                Text(issue).foregroundStyle(FlightDeck.warning)
            }
            HStack {
                Button("Discard", action: discard)
                Spacer()
                Button("Add to draft") {
                    guard let chat = model.activeChat else { return }
                    do {
                        try model.commitImport([file.wrappedValue], for: chat)
                        discard()
                    } catch { item.issue = error.localizedDescription }
                }.disabled(model.busy || file.wrappedValue.emptyText || bytes > 4096)
            }
        } else {
            Text(item.issue ?? "Cannot read this file.").foregroundStyle(FlightDeck.warning)
            HStack {
                Button("Discard", action: discard)
                Spacer()
                Button("Retry") {
                    discard()
                    if !model.prepareFiles([item.url]) { model.tabs.pendingFiles.append(item) }
                }.disabled(model.busy || model.fileImport != nil)
            }
        }
    }
}

private struct DraftFilePreview: View {
    @EnvironmentObject private var model: DesktopModel
    let pin: Annotation
    @State private var editing = false

    var body: some View {
        if let image = pin.previewImage {
            Image(nsImage: image).resizable().scaledToFit().frame(maxHeight: 420).accessibilityLabel(pin.label)
        } else {
            let excerpt = SharedExcerpt.parse(pin.context, sequence: 0).first
            if let excerpt, pin.file == nil {
                if editing {
                    TextEditor(text: Binding(get: { excerpt.text }, set: { value in
                        guard let index = model.annotations.firstIndex(where: { $0.id == pin.id }),
                              !model.sending else { return }
                        model.annotations[index].editFileText(value)
                    }))
                    .font(FlightDeck.TypeScale.code).frame(height: 180)
                    .accessibilityLabel("Draft excerpt")
                } else {
                    Text(verbatim: excerpt.text).font(FlightDeck.TypeScale.code).textSelection(.enabled)
                }
                Button(editing ? "Done" : "Edit excerpt") { editing.toggle() }
            } else {
                Text(verbatim: pin.context).font(FlightDeck.TypeScale.code).textSelection(.enabled)
            }
        }
        if !pin.note.isEmpty { Text(verbatim: pin.note).textSelection(.enabled) }
        HStack {
            if pin.file != nil { Button("Open file") { model.reveal(pin) } }
            Button("Edit note") { model.editNote(pin) }
            Spacer()
            Button("Remove") { model.remove(pin) }.disabled(model.sending)
        }
    }
}
