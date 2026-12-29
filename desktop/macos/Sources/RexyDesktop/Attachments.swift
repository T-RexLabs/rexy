import AppKit
import RexyClient
import SwiftUI
import UniformTypeIdentifiers
import WebKit

extension Annotation {
    var contextType: String {
        if image != nil { return "Image" }
        if file != nil { return lines == nil ? "File reference" : "Code excerpt" }
        if reviewLine != nil { return "Review comment" }
        if selection != nil { return selection?.unit == .css ? "Page selection" : "App selection" }
        if context.hasPrefix("Attached file: ") { return "File contents" }
        if context.hasPrefix("From previous project: ") { return "Saved text" }
        return "Note"
    }

    var contextIcon: String {
        if image != nil { return "photo" }
        if file != nil { return lines == nil ? "link" : "chevron.left.forwardslash.chevron.right" }
        if selection != nil { return "viewfinder" }
        return "doc.text"
    }

    var previewImage: NSImage? {
        guard let image, let comma = image.firstIndex(of: ","),
              let data = Data(base64Encoded: String(image[image.index(after: comma)...])) else { return nil }
        return NSImage(data: data)
    }
}

extension DesktopModel {
    func attachmentTitle(_ pin: Annotation) -> String {
        if let text = pin.selection?.replacementText { return "Text · " + text }
        guard let file = pin.file, let root, file.pathComponents.starts(with: root.pathComponents),
              annotations.contains(where: {
                  $0.file != file && $0.file?.lastPathComponent == file.lastPathComponent
              }) else { return pin.targetTitle }
        let folders = file.deletingLastPathComponent().pathComponents.dropFirst(root.pathComponents.count)
        return (Array(folders) + [pin.targetTitle]).joined(separator: "/")
    }

    var hasMessageContext: Bool {
        !annotations.isEmpty || !options.goal.isEmpty || options.plan || (suggestActions && !offline)
            || (includePrevious && !continuation.isEmpty)
    }

    var currentFileAttached: Bool {
        guard let file = commandFile else { return false }
        return annotations.contains { $0.file == file && $0.lines == nil }
    }

    func reference(for excerpt: Annotation) -> Annotation? {
        guard hasProject, let root, let reference = excerpt.fileReference(in: root),
              !annotations.contains(where: { $0.file == reference.file && $0.lines == nil }) else { return nil }
        return reference
    }

    func attachedNote(on surface: UUID, for selection: SurfaceSelection) -> Annotation? {
        annotations.first { $0.surfaceID == surface && $0.selection == selection }
    }

    /// Selection alone stays local. A completed gesture can stage a change.
    var pendingWebSelection: Annotation? {
        guard layout == .split, case .browser(let browser) = tabs.active.content,
              browser.picking, let selection = browser.history.current,
              attachedNote(on: browser.surfaceID, for: selection) == nil
        else { return nil }
        return browser.annotation(tabID: tabs.active.id, selection: selection)
    }

    /// Keep a route to earlier unattached moves when focus moves to a new target.
    var otherWebMoves: [Annotation] {
        guard layout == .split, case .browser(let browser) = tabs.active.content, browser.picking else { return [] }
        let moves = browser.history.placements
        return moves.keys.sorted().compactMap { id in
            guard id != browser.history.current?.webTargetID, let value = moves[id],
                  attachedNote(on: browser.surfaceID, for: value) == nil else { return nil }
            return browser.annotation(tabID: tabs.active.id, selection: value)
        }
    }

    func pickAttachments() {
        let panel = NSOpenPanel()
        if hasProject {
            panel.directoryURL = root
            panel.message = "Attach project file references to this message."
        } else {
            panel.message = "Attach the contents of small UTF-8 text files. Review the draft before sending."
        }
        panel.allowsMultipleSelection = true
        if panel.runModal() == .OK, attachFiles(panel.urls, openTabs: false) { revealConversation() }
    }

    func attachFiles(_ urls: [URL], openTabs: Bool = true) -> Bool {
        guard !busy, sessionID != nil, let root, !urls.isEmpty else { return false }
        if !hasProject {
            var pending = [Annotation]()
            for url in urls {
                guard let item = Self.textAttachment(url) else {
                    error = "Choose small, regular UTF-8 text files without credentials. Nothing was attached."
                    return false
                }
                pending.append(item)
                guard message(with: annotations + pending).utf8.count <= 4096 else {
                    error = "These files would exceed the 4096-byte message limit. Nothing was attached."
                    return false
                }
            }
            for item in pending { attach(item) }
            return true
        }
        let base = root.resolvingSymlinksInPath().standardizedFileURL
        var files: [(url: URL, path: String)] = []
        for url in urls {
            guard url.isFileURL else {
                error = "Choose local project files only."
                return false
            }
            let resolved = url.resolvingSymlinksInPath().standardizedFileURL
            let path = resolved.pathComponents.dropFirst(base.pathComponents.count).joined(separator: "/")
            guard resolved.pathComponents.starts(with: base.pathComponents),
                  let file = WorkspaceReference.file(path, root: base) else {
                error = "Choose a regular file inside this project."
                return false
            }
            files.append((file, path))
        }

        // Opening a tab changes the active selection. Validate the entire drop first.
        for file in files {
            if annotations.contains(where: { $0.file == file.url && $0.lines == nil }) { continue }
            if openTabs { tabs.show(.files(file.url)) }
            attach(Annotation(tabID: openTabs ? tabs.active.id : UUID(), file: file.url, path: file.path))
        }
        return true
    }

    // A standalone conversation has no file tools. Snapshot only the selected
    // text, without granting access to a directory or forwarding the local path.
    private static func textAttachment(_ url: URL) -> Annotation? {
        let name = url.lastPathComponent
        guard url.isFileURL, !name.lowercased().hasPrefix(".env"),
              !["pem", "key", "p12"].contains(url.pathExtension.lowercased()),
              !name.hasPrefix("id_rsa"), !name.hasPrefix("id_ed25519") else { return nil }
        let fd = open(url.path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
        guard fd >= 0 else { return nil }
        let file = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        defer { try? file.close() }
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_mode & S_IFMT == S_IFREG,
              (1...4096).contains(info.st_size),
              let data = try? file.read(upToCount: 4097), data.count == info.st_size,
              !data.contains(0), let text = String(data: data, encoding: .utf8) else { return nil }
        var item = Annotation(tabID: UUID(), control: "Attached file: " + name + "\n" + text)
        item.localLabel = name
        return item
    }

    func pasteImage() {
        guard !offline && provider != .anthropic else {
            error = "Connect an image-capable ChatGPT or OpenAI model to paste a screenshot."
            return
        }
        guard !busy, let image = NSImage(pasteboard: .general),
              let data = image.tiffRepresentation, let rep = NSBitmapImageRep(data: data),
              let png = rep.representation(using: .png, properties: [:]) else {
            error = "Copy an image or screenshot to the clipboard first."
            return
        }
        if let item = imageAttachment(png, rep: rep, title: "Image") { attach(item) }
    }

    var editingWebNote: Bool {
        guard layout != .chat, case .browser(let browser) = tabs.active.content else { return false }
        return browser.noteEditor != nil || browser.reselecting != nil
    }

    var canAttachPreview: Bool {
        guard !offline, provider != .anthropic, !busy, layout != .chat,
              case .browser(let browser) = tabs.active.content else { return false }
        return browser.pageLoaded && !browser.loading
    }

    /// The user reviews the visible WebKit viewport before adding it. Never
    /// capture a window, the desktop chrome or a different conversation.
    func reviewPageImage() {
        guard canAttachPreview, case .browser(let browser) = tabs.active.content else { return }
        let page = browser.pageID
        let config = WKSnapshotConfiguration()
        config.snapshotWidth = NSNumber(value: min(720, browser.webView.bounds.width))
        browser.webView.takeSnapshot(with: config) { [weak self, weak browser] image, _ in
            guard let self, let browser, self.canAttachPreview, self.editor == nil,
                  case .browser(let current) = self.tabs.active.content,
                  current === browser, browser.pageID == page else { return }
            guard let data = image?.tiffRepresentation, let rep = NSBitmapImageRep(data: data),
                  let png = rep.representation(using: .png, properties: [:]) else {
                self.error = "Could not capture the page. Try again after it loads."
                return
            }
            self.editor = self.imageAttachment(png, rep: rep, title: "Page screenshot")
        }
    }

    private func imageAttachment(_ png: Data, rep: NSBitmapImageRep, title: String) -> Annotation? {
        let images = annotations.compactMap(\.image)
        guard png.count <= 2_949_000, images.count < 8,
              images.reduce(0, { $0 + $1.utf8.count }) + 22 + 4 * ((png.count + 2) / 3) <= 3_932_160 else {
            error = "This image exceeds the message limit. Crop it or remove another image."
            return nil
        }
        return Annotation(tabID: tabs.active.id, image: "data:image/png;base64," + png.base64EncodedString(),
                          label: "\(title) · \(rep.pixelsWide) × \(rep.pixelsHigh)")
    }

    func reveal(_ pin: Annotation) {
        if let target = pin.reviewLine {
            guard !disconnected, !review.deciding, let edit = review.items.first(where: target.belongs) else {
                error = "Cannot open proposal #\(target.proposal) right now. Your comment is still attached."
                return
            }
            showEdits(edit, line: target.lineID)
            return
        }
        if isSavedSelection(pin) {
            if pin.selection?.unit == .css { reselect(pin) }
            else { editor = pin }
            return
        }
        if pin.file == nil && pin.surfaceID == nil { editor = pin; return }
        if let file = pin.file {
            guard let root, file.pathComponents.starts(with: root.pathComponents),
                  WorkspaceReference.isAvailable(file) else {
                error = "Cannot open \(file.lastPathComponent). The file is unavailable or its path has changed. Your note is still attached."
                return
            }
            revealWorkspace()
            tabs.showFile(file, lines: pin.lines)
            return
        }
        revealWorkspace()
        guard let tab = tabs.items.first(where: { $0.id == pin.tabID }) else { editor = pin; return }
        tabs.select(tab)
        guard let selection = pin.selection else { editor = pin; return }
        switch tab.content {
        case .browser(let browser) where browser.surfaceID == pin.surfaceID && browser.picking:
            browser.cancelLookup()
            browser.history.record(selection)
            if selection.webTargetID != nil {
                browser.remeasureTargets(in: browser.webView.bounds.size)
            }
        case .app where tabs.appWindow.surfaceID == pin.surfaceID && tabs.appWindow.frozen:
            tabs.appWindow.annotate()
            tabs.appWindow.history.record(selection)
        default:
            editor = pin
        }
    }
}

struct AttachmentStrip: View {
    let pending: Annotation?
    let otherMoves: [Annotation]
    @EnvironmentObject private var model: DesktopModel

    var body: some View {
        ScrollViewReader { reader in
            ScrollView(.horizontal) {
                chips.font(FlightDeck.TypeScale.secondary)
            }
            .scrollIndicators(.hidden)
            .fixedSize(horizontal: false, vertical: true)
            .onChange(of: model.annotations.count) { previous, count in
                if count > previous, let latest = model.annotations.last {
                    reader.scrollTo(latest.id, anchor: .trailing)
                }
            }
        }
    }

    private var chips: some View {
        HStack(spacing: 6) {
            if let pending {
                Button { model.attach(pending) } label: {
                    Label("Attach \(pending.targetTitle)", systemImage: "plus")
                        .lineLimit(1).truncationMode(.middle)
                        .padding(.horizontal, 8).padding(.vertical, 6)
                        .frame(maxWidth: 250).fixedSize(horizontal: true, vertical: false)
                        .foregroundStyle(FlightDeck.accent)
                        .overlay(RoundedRectangle(cornerRadius: FlightDeck.Radius.compact)
                            .strokeBorder(FlightDeck.accent.opacity(0.6), style: StrokeStyle(dash: [4, 3])))
                }
                .help(pending.selection?.replacementText == nil
                      ? "Attach this selection without a note. Page text stays local."
                      : "Attach the proposed text without the original label.")
            }
            if !otherMoves.isEmpty {
                Button {
                    for move in otherMoves { model.attach(move) }
                } label: {
                    Label(otherMoves.count == 1 ? "Attach other change" : "Attach \(otherMoves.count) other changes",
                          systemImage: "plus")
                        .lineLimit(1).fixedSize().padding(.horizontal, 8).padding(.vertical, 6)
                        .foregroundStyle(FlightDeck.accent)
                }
                .help(otherMoves.map(\.text).joined(separator: "\n"))
            }
            ForEach(Array(model.annotations.enumerated()), id: \.element.id) { index, pin in
                let target = model.attachmentTitle(pin)
                let saved = model.isSavedSelection(pin)
                let title = saved ? "Saved · " + target : target
                let label = model.annotations.count > 1 ? "\(index + 1) · \(title)" : title
                let reselect = saved && pin.selection?.unit == .css
                HStack {
                    Button { model.reveal(pin) } label: {
                        Label(label, systemImage: saved ? "clock" : pin.contextIcon)
                            .lineLimit(1).truncationMode(.middle).frame(maxWidth: 200)
                    }
                    .accessibilityLabel("\(reselect ? "Reselect" : pin.contextType) · \(label)")
                    .help((reselect ? "Reselect on page" : pin.contextType) + " · " + target +
                          (pin.note.isEmpty ? "" : "\n" + pin.note))
                    Button { model.editNote(pin) } label: { Image(systemName: "pencil") }
                        .accessibilityLabel("Edit annotation \(label)")
                    Button { model.remove(pin) } label: { Image(systemName: "xmark") }
                        .accessibilityLabel("Remove attachment \(label)")
                }
                .padding(.horizontal, 8).padding(.vertical, 6)
                .foregroundStyle(FlightDeck.accent)
                .background(FlightDeck.accent.opacity(0.08), in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
                .overlay(RoundedRectangle(cornerRadius: FlightDeck.Radius.compact)
                    .strokeBorder(FlightDeck.accent.opacity(0.4)).allowsHitTesting(false))
                .onHover { model.review.highlightedNote = $0 ? pin.id : nil }
                .onDisappear { if model.review.highlightedNote == pin.id { model.review.highlightedNote = nil } }
                .id(pin.id)
            }
        }
    }
}
