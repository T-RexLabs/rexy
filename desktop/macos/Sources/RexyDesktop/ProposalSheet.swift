import AppKit
import UniformTypeIdentifiers
import RexyClient
import SwiftUI

struct ProposalSheet: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    @State private var path = ""
    @State private var selector = ""
    @State private var problem: String?

    private var request: Result<Prompt, Error> {
        Result {
            if model.offline {
                guard model.annotations.count == 1, let move = model.annotations.first?.selection, move.unit == .css else {
                    throw ClientError("Offline proposals support one web move. Use a configured provider for other notes.")
                }
                return try ReviewRequest.offlineMove(message: model.message, path: path, selector: selector,
                                                     selection: move)
            }
            return try ReviewRequest.proposal(message: model.message, path: path)
        }
    }

    var body: some View {
        let preview = request
        return VStack(alignment: .leading, spacing: 16) {
            Label("Propose changes", systemImage: "arrow.triangle.branch").font(.title2.bold())
            Text("This conversation will stay in Review mode. Rexy can read project files and propose edits. Only your approval can apply a diff.")
                .foregroundStyle(FlightDeck.muted)
            if model.offline {
                Text("Offline example · Append a CSS translate rule for one dragged element. Choose the stylesheet and enter the selector that should move.")
                    .foregroundStyle(FlightDeck.working)
                TextField("Selector, e.g. .headline", text: $selector)
            } else {
                Text("Your configured provider receives the request below and can inspect the project. Give a source hint if several elements might match.")
            }
            HStack {
                Button(model.offline ? "Choose CSS File…" : "Choose Source Hint…") { choose() }
                Text(path.isEmpty ? (model.offline ? "Required" : "Optional") : path)
                    .lineLimit(1).truncationMode(.middle).foregroundStyle(FlightDeck.muted)
                    .help(path)
                if !path.isEmpty {
                    Button { path = "" } label: { Image(systemName: "xmark.circle") }
                        .buttonStyle(.plain)
                }
            }
            if let problem { Text(problem).foregroundStyle(FlightDeck.warning) }
            switch preview {
            case .success(let prompt):
                Text("Request · \(prompt.text.utf8.count) bytes").font(.headline)
                ScrollView {
                    Text(verbatim: prompt.text).font(.body.monospaced())
                        .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding(12)
                .frame(height: 155)
                .background(FlightDeck.background, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
            case .failure(let error):
                Text(error.localizedDescription).foregroundStyle(FlightDeck.warning)
            }
            HStack {
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Spacer()
                Button("Propose changes") {
                    guard case .success(let prompt) = preview else { return }
                    dismiss()
                    model.send(proposal: prompt)
                }
                .buttonStyle(.borderedProminent)
                .disabled((try? preview.get()) == nil || model.sending || model.review.deciding)
            }
        }
        .padding(24)
        .frame(width: 520)
        .background(FlightDeck.field)
    }

    private func choose() {
        guard let root = model.root?.resolvingSymlinksInPath() else { return }
        let panel = NSOpenPanel()
        panel.directoryURL = root
        if model.offline, let css = UTType(filenameExtension: "css") {
            panel.allowedContentTypes = [css]
        }
        guard panel.runModal() == .OK, let url = panel.url?.resolvingSymlinksInPath() else { return }
        guard url.pathComponents.starts(with: root.pathComponents),
              !model.offline || url.pathExtension.lowercased() == "css" else {
            problem = model.offline ? "Select a CSS file inside this project." : "Select a file inside this project."
            return
        }
        problem = nil
        path = url.pathComponents.dropFirst(root.pathComponents.count).joined(separator: "/")
    }
}
