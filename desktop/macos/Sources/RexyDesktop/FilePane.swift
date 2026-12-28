import AppKit
import RexyClient
import SwiftUI

struct FilePane: View {
    @EnvironmentObject private var model: DesktopModel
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
                Text(file?.lastPathComponent ?? model.root?.lastPathComponent ?? "Files")
                    .lineLimit(1).truncationMode(.middle).help(file?.path ?? "")
                if let file {
                    Button { NSWorkspace.shared.activateFileViewerSelecting([file]) } label: {
                        Image(systemName: "folder")
                    }
                    .buttonStyle(.plain)
                    .help("Reveal in Finder")
                    .accessibilityLabel("Reveal file in Finder")
                }
                Spacer()
                Button("Open File…") { model.chooseFile() }
            }
            .padding(.horizontal, 12).frame(height: 44)
            Divider()
            HSplitView {
                if let root = model.root, showTree || file == nil {
                    DirectoryList(root: root, folder: $folder, file: file)
                        .frame(minWidth: 140, idealWidth: 185, maxWidth: file == nil ? .infinity : 225)
                }
                if let file {
                    TextPreview(file: file, diff: ["diff", "patch"].contains(file.pathExtension))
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

    private var matches: [Entry] {
        query.isEmpty ? entries : entries.filter { $0.id.lastPathComponent.localizedStandardContains(query) }
    }

    private struct Entry: Identifiable {
        let id: URL
        let isDirectory: Bool
    }

    var body: some View {
        VStack(alignment: .leading) {
            Button { folder = folder?.deletingLastPathComponent() } label: {
                Label((folder ?? root).lastPathComponent, systemImage: "arrow.up")
                    .lineLimit(1)
            }
            .disabled(folder == nil || folder?.standardizedFileURL.path == root.standardizedFileURL.path)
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
                            else { model.tabs.show(.files(entry.id)) }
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
        .task(id: folder) {
            query = ""
            entries = []
            issue = nil
            guard let folder else { return }
            listing = true
            defer { if !Task.isCancelled { listing = false } }
            do {
                let list = try await Task.detached { try Self.list(folder) }.value
                if !Task.isCancelled { entries = list }
            } catch {
                if !Task.isCancelled { issue = error.localizedDescription }
            }
        }
    }

    nonisolated private static func list(_ url: URL) throws -> [Entry] {
        let keys: [URLResourceKey] = [.isDirectoryKey, .isRegularFileKey, .isSymbolicLinkKey]
        let urls = try FileManager.default.contentsOfDirectory(at: url, includingPropertiesForKeys: keys,
                                                               options: .skipsHiddenFiles)
        return urls.compactMap { path -> Entry? in
            guard let info = try? path.resourceValues(forKeys: Set(keys)), info.isSymbolicLink == false,
                  info.isDirectory == true || info.isRegularFile == true else { return nil }
            return Entry(id: path, isDirectory: info.isDirectory == true)
        }.sorted { a, b in
            if a.isDirectory != b.isDirectory { return a.isDirectory }
            return a.id.lastPathComponent.localizedStandardCompare(b.id.lastPathComponent) == .orderedAscending
        }
    }
}

struct TextPreview: View {
    let file: URL
    let diff: Bool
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
            ScrollView(wraps ? .vertical : [.horizontal, .vertical]) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(lines.indices, id: \.self) { i in
                        let line = lines[i]
                        HStack(alignment: .firstTextBaseline, spacing: 10) {
                            if numbers {
                                Text("\(i + 1)").foregroundStyle(FlightDeck.line)
                                    .frame(width: 40, alignment: .trailing)
                            }
                            CodeLine(line: line, tokens: syntax?.lines[i])
                                .fixedSize(horizontal: !wraps, vertical: true)
                        }
                        .padding(.vertical, 2)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(lineColor(line))
                    }
                }
                .padding(.vertical, 12)
                .font(.system(.body, design: .monospaced))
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
            Divider()
            HStack {
                Label("Read only", systemImage: "lock")
                if syntax != nil, let language = Syntax.languages[file.pathExtension.lowercased()] {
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
        .task(id: ReadRequest(file: file, token: reload)) {
            source = ""
            lines = []
            syntax = nil
            copied = false
            problem = nil
            loading = true
            defer { if !Task.isCancelled { loading = false } }
            do {
                let (text, content) = try await Task.detached {
                    let source = try Self.read(file)
                    let rows = source.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
                    return (source, rows)
                }.value
                guard !Task.isCancelled else { return }
                source = text
                lines = content
                loading = false
                let parsed = await Syntax.parse(text, extension: file.pathExtension.lowercased(), binary: CodeLine.helper)
                if !Task.isCancelled { syntax = parsed }
            } catch {
                if !Task.isCancelled { problem = error.localizedDescription }
            }
        }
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
        let resource = try url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey])
        guard resource.isRegularFile == true, resource.isSymbolicLink != true else {
            throw ClientError("Choose a regular file.")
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
