import ApplicationServices
import SwiftUI
import RexyClient

private enum MacControl {
    static func sample() throws -> String {
        guard AXIsProcessTrusted(), let point = CGEvent(source: nil)?.location else {
            throw ClientError("Accessibility access or the pointer is unavailable.")
        }
        let system = AXUIElementCreateSystemWide()
        AXUIElementSetMessagingTimeout(system, 0.4)
        var object: AXUIElement?
        let status = AXUIElementCopyElementAtPosition(system, Float(point.x), Float(point.y), &object)
        guard status == .success, let element = object else {
            throw ClientError("No accessible control found. Try a visible control in another app.")
        }

        // Intentionally omit titles, values, identifiers and screenshots from the capture.
        let role = attribute(element, kAXRoleAttribute) as? String ?? "Unknown"
        guard let origin = attribute(element, kAXPositionAttribute),
              let dimensions = attribute(element, kAXSizeAttribute),
              CFGetTypeID(origin) == AXValueGetTypeID(),
              CFGetTypeID(dimensions) == AXValueGetTypeID() else {
            throw ClientError("The selected control does not expose its frame.")
        }
        var position = CGPoint.zero
        var size = CGSize.zero
        guard AXValueGetValue(origin as! AXValue, .cgPoint, &position),
              AXValueGetValue(dimensions as! AXValue, .cgSize, &size) else {
            throw ClientError("The control moved or its frame became unavailable.")
        }
        let frame = String(format: "%.0f, %.0f, %.0f, %.0f", position.x, position.y, size.width, size.height)
        return "Mac control \(role.prefix(64)) · screen x, y, width, height (\(frame)) pt."
    }

    private static func attribute(_ element: AXUIElement, _ key: String) -> CFTypeRef? {
        var result: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, key as CFString, &result) == .success else {
            return nil
        }
        return result
    }
}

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
