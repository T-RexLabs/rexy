import AppKit
import RexyClient

extension WindowSource {
    // Limit the lookup to the one window returned by ScreenCaptureKit.
    func matchesCapture(_ geometry: WindowGeometry) -> Bool {
        guard let windowID, windowID != kCGNullWindowID, let process, !process.isTerminated,
              pid > 0, pid != getpid(), !bundleID.isEmpty,
              let app = NSRunningApplication(processIdentifier: pid), !app.isTerminated,
              app.isEqual(process), app.bundleIdentifier == bundleID,
              let windows = CGWindowListCopyWindowInfo(.optionIncludingWindow, windowID) as? [[String: Any]],
              windows.count == 1, let info = windows.first,
              info[kCGWindowNumber as String] as? CGWindowID == windowID,
              info[kCGWindowOwnerPID as String] as? pid_t == pid,
              let bounds = info[kCGWindowBounds as String] as? NSDictionary,
              let frame = CGRect(dictionaryRepresentation: bounds) else { return false }
        return frame == geometry.screen
    }
}

/// A non-persistent, read-only observation. IDs are local to one frozen
/// snapshot and cannot be used as input to any AX operation.
struct WindowInspection: Sendable {
    struct Checkbox: Identifiable, Sendable {
        let id = UUID()
        let frame: CGRect
        let checked: Bool
        let canPress: Bool

        func scaled(from size: CGSize, to viewport: CGSize) -> CGRect {
            let x = viewport.width / size.width, y = viewport.height / size.height
            return CGRect(x: frame.minX * x, y: frame.minY * y,
                          width: frame.width * x, height: frame.height * y)
        }

        var summary: String {
            let state = checked ? "On" : "Off"
            let action = canPress ? (checked ? "Would turn off" : "Would turn on") : "Unavailable"
            return "Checkbox · \(state) · \(action)"
        }
    }

    let generation: UUID
    let geometry: WindowGeometry
    let boxes: [Checkbox]

    init(source: WindowSource, geometry: WindowGeometry, boxes: [Checkbox]) {
        self.generation = source.generation
        self.geometry = geometry
        let bounds = CGRect(origin: .zero, size: geometry.screen.size)
        self.boxes = boxes.filter { candidate in
            !candidate.frame.isEmpty && bounds.contains(candidate.frame) &&
            !boxes.contains { $0.id != candidate.id && $0.frame.intersects(candidate.frame) }
        }
    }
}
