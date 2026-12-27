import AppKit
import SwiftUI

struct InspectorWorkspace: View {
    private enum Pane: String, CaseIterable {
        case browser = "Browser"
        case files = "Files"
        case app = "Mac app"

        var symbol: String {
            switch self {
            case .browser: "globe"
            case .files: "doc.text"
            case .app: "macwindow"
            }
        }
    }

    @State private var pane = Pane.browser
    @StateObject private var browser = BrowserModel()
    @State private var file: URL?

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 4) {
                ForEach(Pane.allCases, id: \.self) { item in
                    Button {
                        pane = item
                    } label: {
                        Label(item.rawValue, systemImage: item.symbol)
                            .padding(.horizontal, 12)
                            .padding(.vertical, 7)
                            .background(item == pane ? FlightDeck.selection : .clear,
                                        in: RoundedRectangle(cornerRadius: 7))
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(item == pane ? .isSelected : [])
                }
                Spacer()
            }
            .padding(9)
            Divider()
            switch pane {
            case .browser: BrowserPane(browser: browser)
            case .files: FilePane(file: $file)
            case .app: MacPicker()
            }
        }
        .background(FlightDeck.field)
    }
}

private struct FilePane: View {
    @EnvironmentObject private var model: DesktopModel
    @Binding var file: URL?
    @State private var contents = ""

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text(file?.lastPathComponent ?? "Read only").lineLimit(1)
                Spacer()
                Button("Open File…") {
                    let panel = NSOpenPanel()
                    panel.directoryURL = model.root
                    panel.allowsMultipleSelection = false
                    if panel.runModal() == .OK {
                        file = panel.url
                    }
                }
            }
            .padding(12)
            Divider()
            if let file {
                ScrollView([.horizontal, .vertical]) {
                    Text(contents)
                        .font(.system(.body, design: .monospaced))
                        .textSelection(.enabled)
                        .padding()
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .task(id: file) {
                    contents = ""
                    let text = await Task.detached { Self.read(file) }.value
                    if !Task.isCancelled { contents = text }
                }
            } else {
                ContentUnavailableView("Open a text file", systemImage: "doc.text",
                                       description: Text("Files you view here stay out of the conversation."))
            }
        }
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
