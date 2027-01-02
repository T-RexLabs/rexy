import AppKit
import RexyClient
import SwiftUI

@main
enum DesktopEntry {
    // SwiftUI constructs App without arguments. Hand off the decoded index
    // once so that normal launch never parses a large history twice.
    @MainActor static var launchIndex: [String: ProjectHistory]?

    @MainActor static func main() {
        #if REXY_SCREENSHOTS
        RexyDesktopApp.main()
        #else
        do {
            let root = try DesktopModel.support()
            let lock = try DesktopDataLock(root: root)
            defer { withExtendedLifetime(lock) {} }
            let defaults = UserDefaults.standard
            let build = Int(Bundle.main.infoDictionary?["CFBundleVersion"] as? String ?? "0") ?? 0
            let store = DesktopBackup(root: root, build: build, defaults: defaults)
            launchIndex = try? DesktopBackup.projectIndex(defaults.object(forKey: DesktopModel.historyKey))
            if launchIndex == nil || store.requiresRecovery || defaults.bool(forKey: "desktop.openRecovery") ||
                CommandLine.arguments.contains("--recovery") || NSEvent.modifierFlags.contains(.option) {
                defaults.removeObject(forKey: "desktop.openRecovery")
                RecoveryApp.store = store
                RecoveryApp.main()
            } else {
                if build > 0 { defaults.set(build, forKey: "desktop.dataBuild") }
                RexyDesktopApp.main()
            }
        } catch {
            _ = NSApplication.shared
            let alert = NSAlert()
            alert.messageText = "Rexy couldn’t open your data"
            alert.informativeText = error.localizedDescription
            alert.runModal()
        }
        #endif
    }
}

// This scene must not construct DesktopModel, connect a provider or resume a chat.
private struct RecoveryApp: App {
    @MainActor static var store: DesktopBackup!
    var body: some Scene {
        Window("Rexy Recovery", id: "recovery") {
            RecoveryView(store: Self.store, damagedIndex: DesktopEntry.launchIndex == nil)
        }
        .windowResizability(.contentSize)
    }
}

private struct RecoveryView: View {
    let store: DesktopBackup
    @State var damagedIndex: Bool
    @State private var records: [DesktopBackup.Record] = []
    @State private var busy = false
    @State private var message = ""
    @State private var failure = false
    @State private var pending = false

    var body: some View {
        VStack(alignment: .leading, spacing: FlightDeck.Spacing.panel) {
            HStack {
                RexyAvatar()
                Text("Recovery").font(FlightDeck.TypeScale.title)
                Spacer()
                Button("Show in Finder") {
                    do {
                        try store.prepareBackups()
                        NSWorkspace.shared.open(store.backups)
                    } catch {
                        failure = true
                        message = error.localizedDescription
                    }
                }
                Button("Refresh") { perform("Finding backups…", success: "") {} }
                Button("Back Up Now") {
                    perform("Creating backup…", success: "Backup created. Copy it to a private location on another disk.") {
                        _ = try store.create()
                    }
                }
                .buttonStyle(.borderedProminent)
                .disabled(pending || damagedIndex)
            }
            Text("Local conversations, drafts, tabs and Library content. Project files, external documents and provider credentials stay separate. Backups are unencrypted.")
                .foregroundStyle(FlightDeck.muted)
            if pending {
                Button("Finish Interrupted Restore") { resume() }
            } else if damagedIndex {
                Text("Rexy couldn’t read the project index. Restore a verified backup to reopen your chats.")
                    .foregroundStyle(FlightDeck.warning)
            } else if store.requiresRecovery {
                Text("A newer build opened this data. Install that build or restore a compatible backup.")
                    .foregroundStyle(FlightDeck.warning)
            }
            ScrollView {
                LazyVStack(spacing: FlightDeck.Spacing.row) {
                    ForEach(records) { record in
                        HStack {
                            VStack(alignment: .leading, spacing: FlightDeck.Spacing.tight) {
                                if record.build == 0 {
                                    Text("Damaged backup").foregroundStyle(FlightDeck.warning)
                                } else {
                                    Text(record.date.formatted(date: .abbreviated, time: .standard))
                                    Text((record.safety ? "Before restore · " : "") + "Build \(record.build) · " +
                                         ByteCountFormatter.string(fromByteCount: record.bytes, countStyle: .file))
                                        .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                                }
                            }
                            Spacer()
                            Button("Reveal") {
                                NSWorkspace.shared.activateFileViewerSelecting([store.backups.appendingPathComponent(record.id.uuidString)])
                            }
                            Button("Verify") {
                                perform("Checking backup…", success: "Checksums and SQLite checks passed.") {
                                    try store.verify(record.id)
                                }
                            }
                            Button("Restore…") { confirm(record) }
                                .disabled(record.build == 0 || record.build > store.build)
                        }
                        .padding(FlightDeck.Spacing.panel)
                        .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
                    }
                }
            }
            .overlay {
                if records.isEmpty && !busy { Text("No backups on this Mac").foregroundStyle(FlightDeck.muted) }
            }
            HStack {
                if busy { ProgressView().controlSize(.small) }
                Text(message.isEmpty ? "Quit and reopen Rexy to return to your chats." : message)
                    .foregroundStyle(failure ? FlightDeck.warning : FlightDeck.muted)
                Spacer()
                Button("Quit Rexy") { NSApp.terminate(nil) }
            }
        }
        .disabled(busy)
        .padding(FlightDeck.Spacing.section)
        .frame(width: 650, height: 440)
        .background(FlightDeck.field).foregroundStyle(FlightDeck.text)
        .preferredColorScheme(.dark).tint(FlightDeck.accent)
        .task {
            if store.interrupted { resume() }
            else { perform("Finding backups…", success: "") {} }
        }
    }

    private func confirm(_ record: DesktopBackup.Record) {
        let prompt = NSAlert()
        prompt.messageText = "Restore the backup from \(record.date.formatted())?"
        prompt.informativeText = pending
            ? "Replace the interrupted restore with this backup? The original safety copy will remain available."
            : "Rexy will first save the current data as a separate backup. This replaces chats, drafts and local Library content. Your project files will not change."
        prompt.addButton(withTitle: "Cancel")
        prompt.addButton(withTitle: "Restore")
        guard prompt.runModal() == .alertSecondButtonReturn else { return }
        perform("Checking and restoring…", success: "Restored. Quit and reopen Rexy to check your chats.") {
            try store.restore(record.id)
        }
    }

    private func resume() {
        perform("Finishing interrupted restore…", success: "Restore complete. Quit and reopen Rexy.") {
            try store.finishRestore()
        }
    }

    private func perform(_ status: String, success: String, action: @escaping () throws -> Void) {
        guard !busy else { return }
        busy = true
        failure = false
        message = status
        Task {
            do {
                let result = await Task.detached(priority: .userInitiated) { [store] in
                    (Result { try action() }, Result { try store.records() })
                }.value
                records = try result.1.get()
                try result.0.get()
                if damagedIndex {
                    damagedIndex = (try? DesktopBackup.projectIndex(store.defaults.object(forKey: DesktopModel.historyKey))) == nil
                }
                message = success
            } catch {
                failure = true
                message = error.localizedDescription
            }
            pending = store.interrupted
            busy = false
        }
    }
}
