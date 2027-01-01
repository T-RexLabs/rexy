import AppKit
import RexyClient
import SwiftUI
import UniformTypeIdentifiers
import WebKit

extension Annotation {
    // Pointer samples carry a role and screen bounds, without a window selection.
    var sampledControlTitle: String? {
        let prefix = "Mac control AX"
        guard selection == nil, context.hasPrefix(prefix),
              let role = context.dropFirst(prefix.count).split(separator: " ").first else { return nil }
        return String(role).replacingOccurrences(of: "([a-z])([A-Z])", with: "$1 $2", options: .regularExpression)
    }

    var contextType: String {
        if isTerminalOutput { return "Terminal output" }
        if image != nil { return "Image" }
        if file != nil { return lines == nil ? "File reference" : "Code excerpt" }
        if reviewLine != nil { return "Review comment" }
        if selection != nil { return selection?.unit == .css ? "Page selection" : "App selection" }
        if context.hasPrefix("Attached file: ") { return "File contents" }
        if context.hasPrefix("From previous project: ") { return "Saved text" }
        return sampledControlTitle ?? "Note"
    }

    var contextIcon: String {
        if isTerminalOutput { return "terminal" }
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
        if let title = pin.sampledControlTitle { return title }
        if let text = pin.selection?.replacementText {
            return pin.targetTitle + " → " + text
        }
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
              browser.annotating, let selection = browser.history.current,
              attachedNote(on: browser.surfaceID, for: selection) == nil
        else { return nil }
        return browser.annotation(tabID: tabs.active.id, selection: selection)
    }

    /// Keep a route to earlier unattached moves when focus moves to a new target.
    var otherWebMoves: [Annotation] {
        guard layout == .split, case .browser(let browser) = tabs.active.content, browser.annotating else { return [] }
        let moves = browser.history.placements
        return moves.keys.sorted().compactMap { id in
            guard id != browser.history.current?.webTargetID, let value = moves[id],
                  attachedNote(on: browser.surfaceID, for: value) == nil else { return nil }
            return browser.annotation(tabID: tabs.active.id, selection: value)
        }
    }

    func pickAttachments() {
        let panel = NSOpenPanel()
        if hasProject { panel.directoryURL = root }
        panel.message = hasProject
            ? "Project text files attach as references. Other files share an image or extracted text when you send."
            : "Choose text, images, PDF, Word, Excel, PowerPoint or ZIP files."
        panel.prompt = "Choose"
        panel.allowsMultipleSelection = true
        if panel.runModal() == .OK { _ = prepareFiles(panel.urls) }
    }

    var canSendImages: Bool { !offline && provider != .anthropic }

    func prepareFiles(_ urls: [URL]) -> Bool {
        guard !busy, let chat = activeChat, fileImport == nil, !urls.isEmpty else { return false }
        var seen = Set<URL>()
        let unique = urls.filter { seen.insert($0).inserted }
        guard unique.count + tabs.pendingFiles.count <= 16 else {
            error = "Review pending files first or choose up to 16 files."
            return false
        }
        let request = FileImport(chat: chat, urls: unique, project: hasProject ? root : nil, imagesAllowed: canSendImages)
        revealConversation()
        fileImport = request
        return true
    }

    func attachFiles(_ urls: [URL], openTabs: Bool = true) -> Bool {
        guard !busy, sessionID != nil, let root, !urls.isEmpty else { return false }
        guard hasProject else { return false }
        let base = root.resolvingSymlinksInPath().standardizedFileURL
        var files: [(url: URL, path: String)] = []
        for url in urls {
            guard url.isFileURL else {
                error = "Choose local project files only."
                return false
            }
            let resolved = url.resolvingSymlinksInPath().standardizedFileURL
            let path = resolved.pathComponents.dropFirst(base.pathComponents.count).joined(separator: "/")
            guard !FileSnapshot.privateName(url.lastPathComponent), !FileSnapshot.privateName(resolved.lastPathComponent),
                  resolved.pathComponents.starts(with: base.pathComponents),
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

    func includingFiles(_ snapshots: [FileSnapshot]) -> [Annotation] {
        var references = Set(annotations.compactMap { $0.lines == nil ? $0.file : nil })
        return annotations + snapshots.map(\.annotation).filter { item in
            guard let file = item.file else { return true }
            return references.insert(file).inserted
        }
    }

    func commitImport(_ snapshots: [FileSnapshot], for chat: SidebarChat, parent: DesktopSpan? = nil) throws {
        let span = DesktopTelemetry.begin(.attachmentCommit, parent: parent)
        defer { span?.finish(failed: true, rows: snapshots.count) }
        guard !busy, activeChat == chat else { throw ClientError("Return to the original chat and choose the files again.") }
        guard !snapshots.isEmpty, !snapshots.contains(where: \.emptyText) else { throw ClientError("Choose text to attach.") }
        let all = includingFiles(snapshots)
        let images = all.compactMap(\.image)
        guard canSendImages || images.isEmpty else { throw ClientError("Choose an image-capable model first.") }
        _ = try Prompt(message(with: all), images: images)
        annotations = all
        revealConversation()
        span?.finish(rows: snapshots.count)
    }

    func pasteImage() {
        guard canSendImages else {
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

    /// Resume before using the pin. Scrolling may change every attachment's coordinates.
    func restoreIfNeeded(_ pin: Annotation, on browser: BrowserModel, target: SurfaceSelection,
                         then action: @escaping (Annotation) -> Void) -> Bool {
        guard browser.interacting || (!target.isInViewport && target.webTargetID != nil) else { return false }
        browser.resumeAnnotations(reveal: target.webTargetID) { [weak self] in
            guard let self, self.tabs.active.id == pin.tabID,
                  let updated = self.annotations.first(where: { $0.id == pin.id }) else { return }
            if let value = updated.selection, !value.isInViewport {
                self.editor = updated
            } else {
                action(updated)
            }
        }
        return true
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
        guard let tab = tabs.items.first(where: { $0.id == pin.tabID }) else { editor = pin; return }
        revealWorkspace()
        tabs.select(tab)
        guard let selection = pin.selection else { editor = pin; return }
        switch tab.content {
        case .browser(let browser) where browser.surfaceID == pin.surfaceID && browser.picking:
            if restoreIfNeeded(pin, on: browser, target: selection, then: { [weak self] in self?.reveal($0) }) { return }
            browser.cancelLookup()
            browser.history.focus(selection)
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
