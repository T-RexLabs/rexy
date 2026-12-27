import AppKit
import SwiftUI

struct FilePane: View {
    @EnvironmentObject private var model: DesktopModel
    let file: URL?
    @State private var showTree = true
    @State private var folder: URL?

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Button { showTree.toggle() } label: { Image(systemName: "sidebar.left") }
                    .disabled(model.root == nil || file == nil)
                    .help("Toggle file list")
                Text(file?.lastPathComponent ?? model.root?.lastPathComponent ?? "Files")
                    .lineLimit(1).help(file?.path ?? "")
                Spacer()
                Button("Open File…") { model.chooseFile() }
            }
            .padding(.horizontal, 12).frame(height: 44)
            Divider()
            HSplitView {
                if let root = model.root, showTree || file == nil {
                    DirectoryList(root: root, folder: $folder, file: file)
                        .frame(minWidth: 140, idealWidth: 185, maxWidth: file == nil ? .infinity : 300)
                }
                if let file {
                    TextPreview(file: file, diff: ["diff", "patch"].contains(file.pathExtension))
                } else if model.root == nil {
                    ContentUnavailableView("Open a text file", systemImage: "doc.text",
                        description: Text("Open a project to browse its files."))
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
    @State private var issue: String?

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
            if let issue { Text(issue).foregroundStyle(FlightDeck.warning) }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    ForEach(entries) { entry in
                        Button {
                            if entry.isDirectory { folder = entry.id }
                            else { model.tabs.show(.files(entry.id)) }
                        } label: {
                            Label(entry.id.lastPathComponent, systemImage: entry.isDirectory ? "folder" : "doc.text")
                                .lineLimit(1)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(6)
                                .background(file == entry.id ? FlightDeck.selection : .clear,
                                            in: RoundedRectangle(cornerRadius: 6))
                                .contentShape(Rectangle())
                        }
                    }
                }
            }
        }
        .buttonStyle(.plain)
        .padding(10)
        .task(id: folder) {
            entries = []
            issue = nil
            guard let folder else { return }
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
    @State private var lines: [String] = []

    var body: some View {
        VStack(spacing: 0) {
            ScrollView([.horizontal, .vertical]) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(lines.indices, id: \.self) { i in
                        let line = lines[i]
                        HStack(alignment: .firstTextBaseline, spacing: 14) {
                            Text("\(i + 1)").foregroundStyle(FlightDeck.line)
                                .frame(width: 48, alignment: .trailing)
                            Text(verbatim: line).textSelection(.enabled).fixedSize()
                        }
                        .padding(.vertical, 2)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(lineColor(line))
                    }
                }
                .padding(.vertical, 12)
                .font(.system(.body, design: .monospaced))
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(FlightDeck.background)
            Divider()
            HStack {
                Label("Read only", systemImage: "lock")
                Spacer()
                Text(diff ? "Unified diff" : "UTF-8")
                Button {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(lines.joined(separator: "\n"), forType: .string)
                } label: { Image(systemName: "doc.on.doc") }
                .help("Copy text")
                .buttonStyle(.plain)
            }
            .foregroundStyle(FlightDeck.muted)
            .padding(.horizontal, 14)
            .frame(height: 36)
        }
        .task(id: file) {
            lines = []
            let content = await Task.detached { Self.read(file).components(separatedBy: "\n") }.value
            if !Task.isCancelled { lines = content }
        }
    }

    private func lineColor(_ line: String) -> Color {
        guard diff else { return .clear }
        if line.hasPrefix("+") { return FlightDeck.addedBackground }
        if line.hasPrefix("-") { return FlightDeck.removedBackground }
        if line.hasPrefix("@@") { return FlightDeck.panel }
        return .clear
    }

    nonisolated private static func read(_ url: URL) -> String {
        do {
            let resource = try url.resourceValues(forKeys: [.isRegularFileKey])
            guard resource.isRegularFile == true else { return "Choose a regular file." }
            let handle = try FileHandle(forReadingFrom: url)
            defer { try? handle.close() }
            let limit = 1_048_576
            let data = try handle.read(upToCount: limit + 1) ?? Data()
            guard data.count <= limit else { return "Choose a file up to 1 MiB." }
            guard !data.contains(0), let text = String(data: data, encoding: .utf8) else {
                return "This viewer supports UTF-8 text files."
            }
            return text
        } catch {
            return error.localizedDescription
        }
    }
}
