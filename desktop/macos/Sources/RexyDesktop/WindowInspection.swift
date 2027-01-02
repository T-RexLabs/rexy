import AppKit
import RexyClient

extension WindowSource {
    // Limit the lookup to the one window returned by ScreenCaptureKit.
    func matchesCapture(_ geometry: WindowGeometry) -> Bool {
        guard let windowID, windowID != kCGNullWindowID, let process, !process.isTerminated,
              pid > 0, pid != getpid(), !bundleID.isEmpty else { return false }
        return Self.verifyCapture {
            guard let app = NSRunningApplication(processIdentifier: pid), let identifier = app.bundleIdentifier else { return nil }
            guard !app.isTerminated, app.isEqual(process), identifier == bundleID else { return false }
            guard let windows = CGWindowListCopyWindowInfo(.optionIncludingWindow, windowID) as? [[String: Any]],
                  !windows.isEmpty else { return nil }
            guard windows.count == 1, let info = windows.first,
                  info[kCGWindowNumber as String] as? CGWindowID == windowID,
                  info[kCGWindowOwnerPID as String] as? pid_t == pid,
                  let bounds = info[kCGWindowBounds as String] as? NSDictionary,
                  let frame = CGRect(dictionaryRepresentation: bounds) else { return false }
            return frame == geometry.screen
        }
    }

    // Window Server can briefly omit a live window. Retry a missing lookup
    // once. An observed mismatch is final, even if a later read would match.
    static func verifyCapture(_ lookup: () -> Bool?) -> Bool {
        lookup() ?? lookup() ?? false
    }
}

/// Local observation. Field contents never enter control descriptions.
struct WindowInspection: Sendable {
    struct Item: Identifiable, Sendable {
        let id = UUID()
        let frame: CGRect
        enum State: Equatable, Sendable {
            case checkbox(Bool)
            case text
            case scroll(Double)
        }
        let state: State
        let available: Bool
        var target: MacControl.Target? = nil

        func scaled(from size: CGSize, to viewport: CGSize) -> CGRect {
            let x = viewport.width / size.width, y = viewport.height / size.height
            return CGRect(x: frame.minX * x, y: frame.minY * y,
                          width: frame.width * x, height: frame.height * y)
        }

        var role: ControlRole {
            switch state {
            case .checkbox: .checkbox
            case .text: .text
            case .scroll: .scroll
            }
        }

        var summary: String {
            switch state {
            case .checkbox(let checked): "Checkbox · \(checked ? "On" : "Off") · \(available ? "Available" : "Unavailable")"
            case .text: "Text field"
            case .scroll(let position): "Vertical scroll · \(Int((position * 100).rounded()))%"
            }
        }

        func accepts(_ value: String) -> Bool {
            switch state {
            case .checkbox: return value == "on" || value == "off"
            case .scroll: return Int(value).map { (0...100).contains($0) && String($0) == value } ?? false
            case .text:
                return value.utf8.count <= 256 && !value.unicodeScalars.contains {
                    CharacterSet.controlCharacters.contains($0) || CharacterSet.newlines.contains($0)
                }
            }
        }
    }

    let generation: UUID
    let geometry: WindowGeometry
    let items: [Item]

    init(source: WindowSource, geometry: WindowGeometry, items: [Item]) {
        self.generation = source.generation
        self.geometry = geometry
        let bounds = CGRect(origin: .zero, size: geometry.screen.size)
        self.items = items.filter { candidate in
            !candidate.frame.isEmpty && bounds.contains(candidate.frame) &&
            !items.contains { $0.id != candidate.id && $0.frame.intersects(candidate.frame) }
        }
    }
}
