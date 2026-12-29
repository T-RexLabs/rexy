import RexyClient
import SwiftUI

extension DesktopModel {
    func execute(_ action: DesktopAction) {
        guard !busy, let root else { return }
        switch action {
        case .web(let url): follow(url)
        case .file(let path): openSource(path, at: nil)
        case .find(let value):
            guard hasProject else {
                error = "Move this chat to a project to inspect its files."
                return
            }
            sourceQuery = SourceQuery(text: value, root: root)
        case .review:
            requestProposal()
        case .select(let selector):
            guard case .browser(let browser) = tabs.active.content, browser.pageLoaded else {
                error = "Select the browser tab you want to inspect first."
                return
            }
            revealWorkspace()
            if !browser.picking { browser.picking = true }
            browser.locate("select", value: selector)
        case .move(let x, let y):
            revealWorkspace()
            let delta = CGSize(width: x, height: y)
            switch tabs.active.content {
            case .browser(let browser) where browser.picking && browser.history.current?.isRegion == false:
                browser.nudge(delta)
            case .app where tabs.appWindow.picking && tabs.appWindow.history.current?.isRegion == false:
                tabs.appWindow.nudge(delta)
            default: error = "Pick a page element or frozen control to move first."
            }
        case .refresh:
            guard case .browser(let browser) = tabs.active.content else {
                error = "Select a browser tab first."
                return
            }
            revealWorkspace()
            browser.reload()
        }
    }

    func openSource(_ path: String, at line: Int?) {
        guard hasProject else {
            error = "Move this chat to a project to inspect its files."
            return
        }
        guard let root, let url = WorkspaceReference.file(path, root: root) else {
            error = "No matching file inside this project."
            return
        }
        revealWorkspace()
        tabs.showFile(url, lines: line.map { $0...$0 })
    }
}

struct SourceQuery: Identifiable {
    let id = UUID()
    let text: String
    let root: URL
}

struct SourceResults: View {
    @EnvironmentObject private var model: DesktopModel
    let query: SourceQuery
    @State private var results: [DesktopAction.Match]?

    var body: some View {
        VStack(alignment: .leading) {
            Text("Find source").font(FlightDeck.TypeScale.title)
            Text(verbatim: query.text).lineLimit(2).foregroundStyle(FlightDeck.inlineCode)
            if let results {
                if results.isEmpty {
                    Text("No match in the scanned source files. Try a shorter phrase or ask Rexy.")
                }
                List(results) { match in
                    Button("\(match.id) · L\(match.line)") {
                        model.sourceQuery = nil
                        model.openSource(match.id, at: match.line)
                    }.buttonStyle(.plain)
                }
            } else { ProgressView() }
            Spacer()
            Button("Close") { model.sourceQuery = nil }.keyboardShortcut(.cancelAction)
        }
        .padding(20).frame(width: 500, height: 360)
        .task(id: query.id) { results = await DesktopAction.sources(containing: query.text, in: query.root) }
    }
}
