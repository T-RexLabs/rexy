import AppKit
import RexyClient
import SwiftUI

@MainActor
final class DesktopModel: ObservableObject {
    @Published private(set) var root: URL?
    @Published private(set) var sessions: [Session] = []
    @Published private(set) var sessionID: String?
    @Published private(set) var transcript = Transcript()
    @Published private(set) var connecting = false
    @Published private(set) var sending = false
    @Published private(set) var offline = true
    @Published var error: String?
    @Published var draft = ""
    @Published var attachment: String?

    private var workspace: Workspace?
    private var stream: Task<Void, Never>?
    private var drafts: [String: (String, String?)] = [:]
    private var pending: Prompt?

    var title: String {
        sessions.first { $0.id == sessionID }?.name ?? "New conversation"
    }

    var message: String {
        [draft, attachment].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: "\n\n")
    }

    func chooseProject(offline: Bool) {
        guard !connecting, !sending else { return }
        let picker = NSOpenPanel()
        picker.canChooseFiles = false
        picker.canChooseDirectories = true
        picker.prompt = offline ? "Open Offline" : "Open with Provider"
        picker.message = offline
            ? "Offline uses the local test provider and separate desktop history."
            : "Rexy will use your configured provider. Messages and project context may leave your Mac."
        guard picker.runModal() == .OK, let url = picker.url else { return }

        connecting = true
        stream?.cancel()
        Task {
            await workspace?.close()
            workspace = nil
            reset()
            self.offline = offline
            do {
                let state = try FileManager.default.url(
                    for: .applicationSupportDirectory, in: .userDomainMask,
                    appropriateFor: nil, create: true
                ).appendingPathComponent("RexyDesktop/Sessions", isDirectory: true)
                let server = try await Workspace.connect(
                    binary: serverURL(), root: url, state: state, offline: offline
                )
                workspace = server
                root = url
                sessions = try await server.sessions()
                await activate(sessions.first?.id ?? UUID().uuidString, on: server)
            } catch {
                self.error = error.localizedDescription
            }
            connecting = false
        }
    }

    private func serverURL() throws -> URL {
        let bundled = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/rexy-server")
        if FileManager.default.isExecutableFile(atPath: bundled.path) {
            return bundled
        }
        if let path = ProcessInfo.processInfo.environment["REXY_DESKTOP_SERVER"], path.hasPrefix("/") {
            return URL(fileURLWithPath: path)
        }
        throw ClientError("Build the app bundle or set REXY_DESKTOP_SERVER to the matching executable.")
    }

    private func reset() {
        root = nil
        sessions = []
        sessionID = nil
        transcript = Transcript()
        draft = ""
        attachment = nil
        pending = nil
        error = nil
        drafts = [:]
    }

    func select(_ id: String) {
        guard let workspace, !connecting, !sending else { return }
        stream?.cancel()
        if let sessionID {
            drafts[sessionID] = (draft, attachment)
        }
        connecting = true
        Task {
            await activate(id, on: workspace)
            connecting = false
        }
    }

    private func activate(_ id: String, on server: Workspace) async {
        error = nil
        sessionID = nil
        transcript = Transcript()
        pending = nil
        (draft, attachment) = drafts[id] ?? ("", nil)
        do {
            try await server.open(id)
            sessions = try await server.sessions()
            sessionID = id
            stream = Task { [weak self] in
                while !Task.isCancelled {
                    do {
                        guard let cursor = self?.transcript.cursor else { return }
                        let page = try await server.events(id, after: cursor)
                        try Task.checkCancellation()
                        guard page.mode == "plan" else {
                            throw ClientError("This conversation is no longer in Plan mode.")
                        }
                        self?.transcript.receive(page)
                        if !page.more {
                            try await Task.sleep(for: .milliseconds(500))
                        }
                    } catch {
                        guard !Task.isCancelled else { return }
                        self?.error = error.localizedDescription
                        self?.sessionID = nil
                        return
                    }
                }
            }
        } catch {
            self.error = error.localizedDescription
        }
    }

    func send() {
        guard let workspace, let sessionID, !sending, !connecting else { return }
        let prompt: Prompt
        do {
            let input = try Prompt(message)
            if let pending, pending.text == input.text {
                prompt = pending
            } else {
                prompt = input
            }
        } catch {
            self.error = error.localizedDescription
            return
        }

        pending = prompt
        sending = true
        error = nil
        Task {
            defer { sending = false }
            do {
                try await workspace.send(prompt, to: sessionID)
                pending = nil
                draft = ""
                attachment = nil
                sessions = try await workspace.sessions()
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}
