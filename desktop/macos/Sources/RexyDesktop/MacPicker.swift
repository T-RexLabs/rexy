import ApplicationServices
import Combine
import SwiftUI
import RexyClient

struct MacPicker: View {
    @EnvironmentObject private var model: DesktopModel
    let tabID: UUID
    @State private var sampling = false
    @State private var sample: String?
    @State private var issue: String?
    @State private var target: NSRunningApplication?
    @State private var controls: WindowControls?
    @State private var loading = false
    @StateObject private var apps = RunningApps()

    var body: some View {
        VStack(spacing: 16) {
            Image(systemName: "cursorarrow.and.square.on.square.dashed")
                .font(.largeTitle)
                .foregroundStyle(FlightDeck.accent)
            Text("Inspect a Mac control").font(FlightDeck.TypeScale.title)
            Text("Select a control from an app’s main window, or start a sample and point at a control. Neither option shares your screen.")
                .multilineTextAlignment(.center)
                .foregroundStyle(FlightDeck.muted)
            Menu(target?.localizedName ?? "Choose App…") {
                ForEach(apps.choices, id: \.processIdentifier) { app in
                    Button(app.localizedName ?? "App") {
                        guard hasAccess() else { return }
                        issue = nil
                        sample = nil
                        controls = nil
                        target = app
                        loading = true
                    }
                }
            }
            .disabled(sampling || loading)
            .task(id: loading) {
                guard loading, let target else { return }
                let pid = target.processIdentifier
                let list = await Task.detached { MacControl.mainWindow(pid: pid) }.value
                guard !Task.isCancelled else { return }
                loading = false
                guard let list, !target.isTerminated else {
                    issue = "No accessible controls found. Show the app’s main window and choose it again."
                    return
                }
                controls = list
            }
            if loading { ProgressView("Reading controls…") }
            if let controls {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 6) {
                        ForEach(controls.elements.indices, id: \.self) { index in
                            let control = controls.elements[index]
                            let size = controls.geometry.screen.size
                            if let selection = SurfaceSelection(control: control, windowSize: size, viewport: size) {
                                Button {
                                    model.editor = Annotation(tabID: tabID, surfaceID: nil,
                                        selection: selection, bundleID: target?.bundleIdentifier)
                                } label: {
                                    VStack(alignment: .leading) {
                                        Text(control.localLabel ?? Self.roleName(control.role)).lineLimit(1)
                                        Text(Self.position(control.frame)).font(FlightDeck.TypeScale.caption.monospacedDigit())
                                            .foregroundStyle(FlightDeck.muted)
                                    }
                                    .padding(8).frame(maxWidth: .infinity, alignment: .leading)
                                    .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
                                }
                                .buttonStyle(.plain)
                                .help("Annotate " + Self.roleName(control.role))
                            }
                        }
                    }
                }
                .frame(height: 180)
            }
            Button(sampling ? "Cancel sample" : "Sample in 3 seconds") {
                if sampling {
                    sampling = false
                } else {
                    start()
                }
            }
            .disabled(loading)
            if let issue {
                Text(issue).foregroundStyle(FlightDeck.warning)
            }
            if let sample {
                Text(sample).font(FlightDeck.TypeScale.code).textSelection(.enabled)
                Button("Add note…") {
                    model.editor = Annotation(tabID: tabID, control: sample)
                }
                .disabled(model.sessionID == nil || model.sending)
            }
        }
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: sampling) {
            guard sampling else { return }
            do {
                try await Task.sleep(for: .seconds(3))
                let value = try await Task.detached { try MacControl.sample() }.value
                guard !Task.isCancelled else { return }
                sample = value
            } catch {
                guard !Task.isCancelled else { return }
                issue = error.localizedDescription
            }
            sampling = false
        }
    }

    private static func roleName(_ role: String) -> String {
        NSAccessibility.Role(rawValue: role).description(with: nil)?.localizedCapitalized ?? role
    }

    private static func position(_ rect: CGRect) -> String {
        String(format: "x %.0f  y %.0f  ·  %.0f × %.0f pt", rect.minX, rect.minY, rect.width, rect.height)
    }

    private func hasAccess() -> Bool {
        let prompt = kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String
        guard AXIsProcessTrustedWithOptions([prompt: true] as CFDictionary) else {
            issue = "Open Rexy Settings → Permissions to allow Accessibility. If Rexy is already on after a rebuild, remove the old entry and add this copy of Rexy.app."
            return false
        }
        return true
    }

    private func start() {
        guard hasAccess() else { return }
        controls = nil
        target = nil
        issue = nil
        sample = nil
        sampling = true
    }
}

private final class RunningApps: ObservableObject {
    @Published private(set) var choices = [NSRunningApplication]()

    init() {
        NSWorkspace.shared.publisher(for: \.runningApplications)
            .map { apps in
                apps.filter { $0.activationPolicy == .regular && $0.processIdentifier != getpid() && !$0.isTerminated }
                    .sorted { ($0.localizedName ?? "") < ($1.localizedName ?? "") }
            }
            .receive(on: DispatchQueue.main)
            .assign(to: &$choices)
    }
}
