import RexyClient
import SwiftUI

extension DesktopModel {
    func execute(_ action: DesktopAction) {
        guard !busy, root != nil else { return }
        switch action {
        case .web(let url): follow(url)
        case .file(let path): openSource(path, at: nil)
        case .find(let value):
            guard hasProject else {
                error = "Move this chat to a project to inspect its files."
                return
            }
            guard DesktopCommand.findInProject.info(self).enabled else { return }
            tabs.projectSearch = ProjectSearch(text: value)
            runCommand(.findInProject)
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
            let delta = CGSize(width: x, height: y)
            switch tabs.active.content {
            case .browser(let browser) where browser.picking && browser.history.current?.isRegion == false:
                revealWorkspace()
                browser.nudge(delta)
            case .app where tabs.appWindow.picking && tabs.appWindow.history.current?.isRegion == false:
                revealWorkspace()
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
