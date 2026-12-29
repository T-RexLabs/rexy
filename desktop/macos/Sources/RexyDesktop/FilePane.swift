import AppKit
import RexyClient
import SwiftUI

struct FilePane: View {
    @EnvironmentObject private var model: DesktopModel
    let tabID: UUID
    let file: URL?
    @State private var treeOverride: Bool?
    @State private var compact = false
    private var showTree: Bool { treeOverride ?? !compact }
    @State private var folder: URL?

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Button { treeOverride = !showTree } label: { Image(systemName: "sidebar.left") }
                    .disabled(model.root == nil || file == nil)
                    .help("Toggle file list")
                if let file, let root = model.root, file.pathComponents.starts(with: root.pathComponents) {
                    Menu {
                        ForEach(file.deletingLastPathComponent().pathComponents.indices.dropFirst(root.pathComponents.count - 1), id: \.self) { i in
                            Button(file.pathComponents[i]) {
                                folder = URL(fileURLWithPath: NSString.path(withComponents: Array(file.pathComponents.prefix(i + 1))))
                                treeOverride = true
                            }
                        }
                    } label: {
                        Text(file.pathComponents.dropFirst(root.pathComponents.count - 1).joined(separator: " › "))
                            .lineLimit(1).truncationMode(.middle)
                    }.menuStyle(.borderlessButton).tint(FlightDeck.text)
                } else {
                    Text(file?.lastPathComponent ?? model.root?.lastPathComponent ?? "Files")
                        .lineLimit(1).truncationMode(.middle).help(file?.path ?? "")
                }
                if file != nil {
                    Button { model.runCommand(.revealFile) } label: {
                        Image(systemName: "folder")
                    }
                    .buttonStyle(.plain)
                    .help("Reveal in Finder")
                    .accessibilityLabel("Reveal file in Finder")
                }
                Spacer()
                if model.hasProject, file != nil {
                    let attached = model.currentFileAttached
                    Button { model.runCommand(.attachReference) } label: {
                        Image(systemName: attached ? "checkmark.circle" : "paperclip")
                    }
                    .buttonStyle(.plain)
                    .help(attached ? "File reference attached" : "Attach the project path to this message")
                    .accessibilityLabel(attached ? "File reference attached" : "Attach file reference")
                    .disabled(!DesktopCommand.attachReference.info(model).enabled)
                }
                if model.hasProject {
                    Button { model.runCommand(.findInProject) } label: {
                        Image(systemName: "text.magnifyingglass")
                    }
                    .buttonStyle(.plain)
                    .help("Find in Project (⇧⌘F)")
                    .accessibilityLabel("Find in Project")
                    .disabled(!DesktopCommand.findInProject.info(model).enabled)
                }
                Button("Open File…") { model.runCommand(.openFile) }
            }
            .padding(.horizontal, 12).frame(height: 44)
            Divider()
            HSplitView {
                if let root = model.root, showTree || file == nil {
                    DirectoryList(root: root, folder: $folder, file: file)
                        .frame(minWidth: 140, idealWidth: 185, maxWidth: file == nil ? .infinity : 225)
                }
                if let file {
                    TextPreview(file: file, diff: ["diff", "patch"].contains(file.pathExtension), tabID: tabID)
                        .id(model.tabs.fileRevision)
                } else if model.root == nil {
                    ContentUnavailableView("Open a text file", systemImage: "doc.text",
                        description: Text("Open a project to browse its files."))
                }
            }
        }
        .background {
            GeometryReader { proxy in
                Color.clear.onChange(of: proxy.size.width < 600, initial: true) { _, narrow in
                    compact = narrow
                }
            }
        }
        .onAppear {
            guard let root = model.root else { return }
            if let file, file.pathComponents.starts(with: root.pathComponents) {
                folder = file.deletingLastPathComponent()
            } else {
                folder = root
            }
        }
    }
}

private struct DirectoryList: View {
    @EnvironmentObject private var model: DesktopModel
    let root: URL
    @Binding var folder: URL?
    let file: URL?
    @State private var entries: [Entry] = []
    @State private var query = ""
    @State private var listing = true
    @State private var issue: String?

    private struct Listing: Equatable {
        let folder: URL?
        let revision: UUID
    }

    private var matches: [Entry] {
        query.isEmpty ? entries : entries.filter { $0.id.lastPathComponent.localizedStandardContains(query) }
    }

    private struct Entry: Identifiable {
        let id: URL
        let isDirectory: Bool
    }

    var body: some View {
        VStack(alignment: .leading) {
            HStack {
                Button { folder = folder?.deletingLastPathComponent() } label: {
                    Label((folder ?? root).lastPathComponent, systemImage: "arrow.up")
                        .lineLimit(1)
                }
                .disabled(folder == nil || folder?.standardizedFileURL.path == root.standardizedFileURL.path)
                Spacer()
                Button { model.diskRevision = UUID() } label: { Image(systemName: "arrow.clockwise") }
                    .help("Refresh folder and file")
                    .accessibilityLabel("Refresh folder and file")
            }
            TextField("Filter this folder", text: $query)
                .textFieldStyle(.roundedBorder)
                .accessibilityLabel("Filter files by name")
            let results = matches
            if let issue {
                Text(issue).foregroundStyle(FlightDeck.warning)
            } else if listing {
                ProgressView().controlSize(.small)
            } else if results.isEmpty {
                Text(query.isEmpty ? "No visible files" : "No matches")
                    .foregroundStyle(FlightDeck.muted)
                if !query.isEmpty { Button("Clear filter") { query = "" } }
            }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    ForEach(results) { entry in
                        Button {
                            if entry.isDirectory { folder = entry.id }
                            else if WorkspaceReference.isAvailable(entry.id) { model.tabs.show(.files(entry.id)) }
                            else { model.error = "This file is unavailable. Refresh the folder and try again." }
                        } label: {
                            Label(entry.id.lastPathComponent, systemImage: entry.isDirectory ? "folder" : "doc.text")
                                .lineLimit(1)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(6)
                                .background(file == entry.id ? FlightDeck.selection : .clear,
                                            in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
                                .contentShape(Rectangle())
                        }
                    }
                }
            }
        }
        .buttonStyle(.plain)
        .padding(10)
        .onChange(of: folder) { query = "" }
        .task(id: Listing(folder: folder, revision: model.diskRevision)) {
            entries = []
            issue = nil
            guard let folder else { return }
            listing = true
            defer { if !Task.isCancelled { listing = false } }
            do {
                let list = try await Task.detached { try Self.list(folder, root: root) }.value
                if !Task.isCancelled { entries = list }
            } catch {
                if !Task.isCancelled { issue = error.localizedDescription }
            }
        }
    }

    nonisolated private static func list(_ url: URL, root: URL) throws -> [Entry] {
        let resolved = url.resolvingSymlinksInPath().standardizedFileURL
        guard resolved.pathComponents.starts(with: root.pathComponents),
              resolved.path == url.standardizedFileURL.path else {
            throw ClientError("The folder path has changed. Open the project folder again.")
        }
        let keys: [URLResourceKey] = [.isDirectoryKey, .isRegularFileKey, .isSymbolicLinkKey]
        let urls = try FileManager.default.contentsOfDirectory(at: url, includingPropertiesForKeys: keys,
                                                               options: .skipsHiddenFiles)
        return urls.compactMap { path -> Entry? in
            guard let info = try? path.resourceValues(forKeys: Set(keys)), info.isSymbolicLink == false,
                  info.isDirectory == true || info.isRegularFile == true else { return nil }
            return Entry(id: path.standardizedFileURL, isDirectory: info.isDirectory == true)
        }.sorted { a, b in
            if a.isDirectory != b.isDirectory { return a.isDirectory }
            return a.id.lastPathComponent.localizedStandardCompare(b.id.lastPathComponent) == .orderedAscending
        }
    }
}

struct TextPreview: View {
    @EnvironmentObject private var model: DesktopModel
    @State private var anchor: Int?
    @State private var selection: ClosedRange<Int>?
    @State private var search = ""
    @State private var jump = ""
    @State private var missingLine: Int?
    @State private var matches: [Int] = []
    @State private var next = 0
    @State private var symbols: [SourceIndex.Symbol] = []
    @State private var finding = false
    @FocusState private var inSearch: Bool
    let file: URL
    let diff: Bool
    var tabID: UUID?
    @State private var source = ""
    @State private var lines: [String] = []
    @State private var syntax: Syntax?
    @State private var wraps = UserDefaults.standard.object(forKey: "desktop.wrap") as? Bool ?? true
    @AppStorage("desktop.showNumbers") private var numbers = true
    @State private var loading = true
    @State private var reload = UUID()
    @State private var copied = false
    @State private var problem: String?

    var body: some View {
        VStack(spacing: 0) {
            ScrollViewReader { reader in
                VStack(spacing: 0) {
                    actions(reader)
                    if finding { findBar(reader) }
                    sourceView
                }
                .onChange(of: model.tabs.lineRequest?.id) { revealRequested(reader) }
                .onChange(of: loading) { if !loading { revealRequested(reader, restoring: true) } }
                .task(id: search) {
                    next = 0
                    matches = []
                    try? await Task.sleep(for: .milliseconds(130))
                    guard !Task.isCancelled else { return }
                    let results = await SourceIndex.matches(search, in: lines)
                    guard !Task.isCancelled else { return }
                    matches = results
                    if let first = results.first { go(first, reader) }
                }
            }
            .onChange(of: model.diskRevision) { reload = UUID() }
            footer
        }
        .task(id: ReadRequest(file: file, token: reload)) { await load() }
    }

    private var sourceView: some View {
            ScrollView(wraps ? .vertical : [.horizontal, .vertical]) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(lines.indices, id: \.self) { i in
                        let line = lines[i]
                        HStack(alignment: .firstTextBaseline, spacing: 10) {
                            if numbers {
                                Button {
                                    select(i + 1, extending: NSEvent.modifierFlags.contains(.shift))
                                } label: {
                                    Text("\(i + 1)").foregroundStyle(selection?.contains(i + 1) == true ? FlightDeck.accent : FlightDeck.line)
                                        .frame(width: 40, alignment: .trailing)
                                }.buttonStyle(.plain).help("Select line · Shift-click for a range")
                            }
                            CodeLine(line: line, tokens: syntax?.lines[i])
                                .fixedSize(horizontal: !wraps, vertical: true)
                        }
                        .padding(.vertical, 2)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(selection?.contains(i + 1) == true ? FlightDeck.active : lineColor(line))
                        .id(i + 1)
                        .contextMenu {
                            Button("Select Line") { select(i + 1, extending: false) }
                            Button("Extend Selection") { select(i + 1, extending: true) }
                            Button("Ask Rexy About Line") { select(i + 1, extending: false); attachSelection() }
                        }
                    }
                }
                .padding(.vertical, 12)
                .font(FlightDeck.TypeScale.code)
            }
            .defaultScrollAnchor(.topLeading)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(FlightDeck.background)
            .overlay {
                if loading {
                    ProgressView("Opening file…")
                } else if let problem {
                    ContentUnavailableView("Cannot preview file", systemImage: "doc.badge.ellipsis",
                                           description: Text(problem))
                }
            }
    }

    private var footer: some View {
        VStack(spacing: 0) {
            Divider()
            HStack {
                Label("Read only", systemImage: "lock")
                if let missingLine {
                    Text("Line \(missingLine) unavailable").foregroundStyle(FlightDeck.warning)
                } else if syntax != nil, let language = Syntax.languages[file.pathExtension.lowercased()] {
                    Text(language).foregroundStyle(FlightDeck.working)
                        .help("Highlighted locally with Tree-sitter")
                }
                Spacer()
                Button { reload = UUID() } label: { Image(systemName: "arrow.clockwise") }
                    .buttonStyle(.plain)
                    .disabled(loading)
                    .help("Reload from disk")
                    .accessibilityLabel("Reload from disk")
                Button { wraps.toggle() } label: {
                    Image(systemName: "text.alignleft")
                        .foregroundStyle(wraps ? FlightDeck.accent : FlightDeck.muted)
                }
                .buttonStyle(.plain)
                .help(wraps ? "Disable line wrapping" : "Wrap long lines")
                .accessibilityLabel("Wrap long lines")
                .accessibilityValue(wraps ? "On" : "Off")
                Button {
                    NSPasteboard.general.clearContents()
                    copied = NSPasteboard.general.setString(source, forType: .string)
                } label: { Image(systemName: copied ? "checkmark" : "doc.on.doc") }
                .disabled(loading || problem != nil)
                .help(copied ? "Copied" : "Copy text")
                .accessibilityLabel(copied ? "Copied" : "Copy text")
                .task(id: copied) {
                    guard copied else { return }
                    try? await Task.sleep(for: .seconds(2))
                    if !Task.isCancelled { copied = false }
                }
                .buttonStyle(.plain)
            }
            .foregroundStyle(FlightDeck.muted)
            .padding(.horizontal, 14)
            .frame(height: 36)
        }
    }

    private func load() async {
            selection = nil
            missingLine = nil
            anchor = nil
            search = ""
            symbols = []
            source = ""
            lines = []
            syntax = nil
            copied = false
            problem = nil
            loading = true
            defer { if !Task.isCancelled { loading = false } }
            do {
                let (text, content, found) = try await Task.detached {
                    let source = try Self.read(file)
                    let rows = source.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
                    return (source, rows, SourceIndex(rows).symbols)
                }.value
                guard !Task.isCancelled else { return }
                symbols = found
                source = text
                lines = content
                loading = false
                let parsed = await Syntax.parse(text, extension: file.pathExtension.lowercased(), binary: CodeLine.helper)
                if !Task.isCancelled { syntax = parsed }
            } catch {
                if !Task.isCancelled { problem = error.localizedDescription }
            }
    }

    private func select(_ line: Int, extending: Bool) {
        if !extending || anchor == nil { anchor = line }
        let start = anchor ?? line
        missingLine = nil
        let range = min(start, line)...max(start, line)
        selection = range
        if let tabID { model.tabs.rememberSelection(range, in: tabID) }
    }

    private func go(_ line: Int, _ reader: ScrollViewProxy) {
        guard (1...max(1, lines.count)).contains(line) else { missingLine = line; return }
        select(line, extending: false)
        reader.scrollTo(line, anchor: .center)
    }

    private func revealRequested(_ reader: ScrollViewProxy, restoring: Bool = false) {
        guard !loading, problem == nil, let tabID,
              let range = model.tabs.takeLines(for: tabID, file: file) ??
                (restoring ? model.tabs.previousSelection(in: tabID) : nil) else { return }
        go(range.lowerBound, reader)
        if range.upperBound > range.lowerBound && range.upperBound <= lines.count {
            select(range.upperBound, extending: true)
        }
    }

    private func selectedText() -> String {
        guard let selection, selection.lowerBound > 0, selection.upperBound <= lines.count else { return "" }
        return lines[(selection.lowerBound - 1)..<selection.upperBound].joined(separator: "\n")
    }

    private func attachSelection() {
        guard let root = model.root, let selection, file.pathComponents.starts(with: root.pathComponents),
              model.sessionID != nil else { model.error = "Select lines inside an open project."; return }
        if let saved = attachedSelection {
            model.editNote(saved)
            return
        }
        let path = file.pathComponents.dropFirst(root.pathComponents.count).joined(separator: "/")
        guard let resolved = WorkspaceReference.file(path, root: root),
              resolved.path == file.path, WorkspaceReference.isAvailable(file) else {
            model.error = "Select a file inside this project."
            return
        }
        let pin = Annotation(tabID: model.tabs.active.id, file: resolved, path: path, lines: selection, excerpt: selectedText())
        model.editor = pin
    }

    private var attachedSelection: Annotation? {
        guard let selection else { return nil }
        return model.annotations.first { $0.file == file && $0.lines == selection }
    }

    private func actions(_ reader: ScrollViewProxy) -> some View {
        HStack {
            Button { finding.toggle(); inSearch = finding } label: { Image(systemName: "magnifyingglass") }
                .keyboardShortcut(DesktopCommand.find.info(model).shortcut).help("Find in file")
                .onChange(of: model.findRequest) {
                    if tabID == model.tabs.active.id { finding = true; inSearch = true }
                }
            TextField("Line", text: $jump).frame(width: 58)
                .onSubmit { if let number = Int(jump) { go(number, reader) } }
            Menu("Symbols") {
                ForEach(symbols) { symbol in
                    Button("\(symbol.name)  ·  \(symbol.id)") { go(symbol.id, reader) }
                }
            }.disabled(symbols.isEmpty).fixedSize()
            Spacer()
            if let selection {
                Text(selection.lowerBound == selection.upperBound ? "L\(selection.lowerBound)" :
                     "L\(selection.lowerBound)–\(selection.upperBound)").lineLimit(1)
                Button { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(selectedText(), forType: .string) }
                    label: { Image(systemName: "doc.on.doc") }.help("Copy selected lines")
                Button(attachedSelection == nil ? "Attach lines…" : "Edit excerpt…") { attachSelection() }
                    .disabled(model.busy)
            }
        }
        .padding(.horizontal, 12).frame(height: 34).controlSize(.small)
    }

    private func findBar(_ reader: ScrollViewProxy) -> some View {
        HStack {
            TextField("Find in file", text: $search).focused($inSearch)
                .onSubmit { advance(1, reader) }.onExitCommand { finding = false; search = "" }
            Text(matches.isEmpty ? "0" : "\(next + 1) / \(matches.count)")
            Button { advance(-1, reader) } label: { Image(systemName: "chevron.up") }
            Button { advance(1, reader) } label: { Image(systemName: "chevron.down") }
        }.padding(8)
    }

    private func advance(_ direction: Int, _ reader: ScrollViewProxy) {
        guard !matches.isEmpty else { return }
        next = (next + direction + matches.count) % matches.count
        go(matches[next], reader)
    }

    private struct ReadRequest: Equatable {
        let file: URL
        let token: UUID
    }

    private func lineColor(_ line: String) -> Color {
        guard diff else { return .clear }
        if line.hasPrefix("+") { return FlightDeck.addedBackground }
        if line.hasPrefix("-") { return FlightDeck.removedBackground }
        if line.hasPrefix("@@") { return FlightDeck.panel }
        return .clear
    }

    nonisolated private static func read(_ url: URL) throws -> String {
        guard WorkspaceReference.isAvailable(url) else {
            throw ClientError("The file is unavailable or its path has changed. Choose a readable regular file.")
        }
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        let limit = 1_048_576
        let data = try handle.read(upToCount: limit + 1) ?? Data()
        guard data.count <= limit else { throw ClientError("Choose a file up to 1 MiB.") }
        guard !data.contains(0), let text = String(data: data, encoding: .utf8) else {
            throw ClientError("This viewer supports UTF-8 text files.")
        }
        return text
    }
}
