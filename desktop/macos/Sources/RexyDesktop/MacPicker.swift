import ApplicationServices
import SwiftUI
import RexyClient

struct MacPicker: View {
    @EnvironmentObject private var model: DesktopModel
    let tabID: UUID
    @State private var sampling = false
    @State private var sample: String?
    @State private var issue: String?

    var body: some View {
        VStack(spacing: 16) {
            Image(systemName: "cursorarrow.and.square.on.square.dashed")
                .font(.largeTitle)
                .foregroundStyle(FlightDeck.accent)
            Text("Inspect a Mac control").font(.title2.bold())
            Text("Start a sample, then point at a control in another window. Rexy reads its role and frame once. No click in the target app is needed.")
                .multilineTextAlignment(.center)
                .foregroundStyle(FlightDeck.muted)
            Button(sampling ? "Cancel sample" : "Sample in 3 seconds") {
                if sampling {
                    sampling = false
                } else {
                    start()
                }
            }
            if let issue {
                Text(issue).foregroundStyle(FlightDeck.warning)
            }
            if let sample {
                Text(sample).font(.body.monospaced()).textSelection(.enabled)
                Button("Add note…") {
                    model.editor = Annotation(tabID: tabID, control: sample)
                }
                .disabled(model.sessionID == nil || model.sending)
            }
        }
        .padding(32)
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

    private func start() {
        let prompt = kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String
        guard AXIsProcessTrustedWithOptions([prompt: true] as CFDictionary) else {
            issue = "Allow Rexy in System Settings → Privacy & Security → Accessibility, then retry."
            return
        }
        issue = nil
        sample = nil
        sampling = true
    }
}
