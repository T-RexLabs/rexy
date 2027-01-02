import AppKit
import ApplicationServices
import Foundation
import CryptoKit
import RexyClient

enum MacControl {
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
        guard belongs(element, to: nil), let role = role(of: element), let frame = frame(of: element),
              WindowGeometry(frame)?.control(role: role, screenFrame: frame, depth: 0) != nil else {
            throw ClientError("Choose a non-secure control in another app with an accessible frame.")
        }
        let bounds = String(format: "%.0f, %.0f, %.0f, %.0f", frame.minX, frame.minY, frame.width, frame.height)
        return "Mac control \(role) · screen x, y, width, height (\(bounds)) pt."
    }

    private static func belongs(_ element: AXUIElement, to expected: pid_t?) -> Bool {
        var pid: pid_t = 0
        return AXUIElementGetPid(element, &pid) == .success && pid > 0 && pid != getpid()
            && (expected == nil || expected == pid)
    }

    private static func role(of element: AXUIElement) -> String? {
        guard let role = attribute(element, kAXRoleAttribute) as? String, role != "AXSecureTextField",
              attribute(element, kAXSubroleAttribute) as? String != "AXSecureTextField" else { return nil }
        return role
    }

    private static func frame(of element: AXUIElement) -> CGRect? {
        guard let origin = attribute(element, kAXPositionAttribute),
              let dimensions = attribute(element, kAXSizeAttribute),
              CFGetTypeID(origin) == AXValueGetTypeID(),
              CFGetTypeID(dimensions) == AXValueGetTypeID() else {
            return nil
        }
        var position = CGPoint.zero
        var size = CGSize.zero
        guard AXValueGetValue(origin as! AXValue, .cgPoint, &position),
              AXValueGetValue(dimensions as! AXValue, .cgSize, &size) else {
            return nil
        }
        return CGRect(origin: position, size: size)
    }

    private static func attribute(_ element: AXUIElement, _ key: String) -> CFTypeRef? {
        var result: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, key as CFString, &result) == .success else {
            return nil
        }
        return result
    }

    // The local picker needs no screen pixels and must never fall back to the
    // system-wide pointer if the selected application's window disappears.
    static func mainWindow(pid: pid_t) -> WindowControls? {
        guard pid > 0, pid != getpid(), AXIsProcessTrusted() else { return nil }
        let app = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(app, 0.4)
        guard let value = attribute(app, kAXMainWindowAttribute) ?? attribute(app, kAXFocusedWindowAttribute),
              CFGetTypeID(value) == AXUIElementGetTypeID() else { return nil }
        let window = value as! AXUIElement
        AXUIElementSetMessagingTimeout(window, 0.4)
        guard belongs(window, to: pid), let rect = frame(of: window), let geometry = WindowGeometry(rect) else {
            return nil
        }
        return snapshot(pid: pid, geometry: geometry)
    }

    // Query only the chosen process. Global hit testing would select Rexy when it covers the window.
    static func snapshot(pid: pid_t, geometry: WindowGeometry) -> WindowControls? {
        let deadline = ContinuousClock.now.advanced(by: .seconds(2))
        guard let window = uniqueWindow(pid, geometry, deadline) else { return nil }
        var elements = [WindowControl]()
        let titles = UserDefaults.standard.bool(forKey: "desktop.inspectControlTitles")
        let containers: Set<String> = ["AXWindow", "AXGroup", "AXScrollArea", "AXWebArea", "AXSplitGroup"]
        visit(window, pid: pid, until: deadline) { node, role, depth in
            if depth > 0, !containers.contains(role), let rect = frame(of: node),
               var control = geometry.control(role: role, screenFrame: rect, depth: depth) {
                if titles, ["AXButton", "AXCheckBox", "AXRadioButton"].contains(role),
                   let name = attribute(node, kAXTitleAttribute) as? String, !name.isEmpty {
                    control.localLabel = String(name.prefix(64))
                }
                elements.append(control)
            }
        }
        guard !elements.isEmpty, let rect = frame(of: window), geometry.uniqueMatch([rect]) != nil else {
            return nil
        }
        return WindowControls(geometry: geometry, elements: elements)
    }

    private static func uniqueWindow(_ pid: pid_t, _ geometry: WindowGeometry,
                                     _ deadline: ContinuousClock.Instant, strict: Bool = false) -> AXUIElement? {
        guard pid > 0, pid != getpid(), AXIsProcessTrusted() else { return nil }
        let app = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(app, 0.2)
        guard let windows = attribute(app, kAXWindowsAttribute) as? [AXUIElement],
              windows.count <= 100 else { return nil }
        var frames = [CGRect]()
        for candidate in windows {
            guard !Task.isCancelled, ContinuousClock.now < deadline else { return nil }
            AXUIElementSetMessagingTimeout(candidate, 0.2)
            let bounds = frame(of: candidate)
            if strict && bounds == nil { return nil }
            frames.append(bounds ?? .null)
        }
        guard let index = geometry.uniqueMatch(frames) else { return nil }
        let window = windows[index]
        guard belongs(window, to: pid) else { return nil }

        return window
    }

    private static func visit(_ window: AXUIElement, pid: pid_t, until deadline: ContinuousClock.Instant,
                              body: (AXUIElement, String, Int) -> Void) {
        var queue = [(window, 0)]
        var cursor = 0
        while cursor < queue.count && ContinuousClock.now < deadline {
            guard !Task.isCancelled else { return }
            let (node, depth) = queue[cursor]
            cursor += 1
            AXUIElementSetMessagingTimeout(node, 0.2)
            guard belongs(node, to: pid), let role = role(of: node) else { continue }
            body(node, role, depth)
            guard depth < 16, queue.count < 600 else { continue }
            var children: CFArray?
            if AXUIElementCopyAttributeValues(node, kAXChildrenAttribute as CFString, 0,
                                               600 - queue.count, &children) == .success,
               let values = children as? [AXUIElement] {
                queue.append(contentsOf: values.map { ($0, depth + 1) })
            }
        }
    }
}

extension MacControl {
    // Keep AX identities on this Mac. Resolve fresh elements for each write.
    struct Target: @unchecked Sendable {
        let window: AXUIElement
        let node: AXUIElement
    }

    private static func writable(_ node: AXUIElement) -> Bool {
        var flag = DarwinBoolean(false)
        return AXUIElementIsAttributeSettable(node, kAXValueAttribute as CFString, &flag) == .success && flag.boolValue
    }

    // Treat errors and unknown text subroles as unavailable. Never inspect a
    // secure value or synthesize typing as a fallback for a read-only field.
    private static func plainText(_ node: AXUIElement) -> Bool {
        guard let role = role(of: node), [kAXTextFieldRole, kAXTextAreaRole].contains(role),
              attribute(node, kAXEnabledAttribute) as? Bool == true, writable(node) else { return false }
        var subrole: CFTypeRef?
        switch AXUIElementCopyAttributeValue(node, kAXSubroleAttribute as CFString, &subrole) {
        case .success:
            guard let name = subrole as? String, ["AXSearchField", "AXStandardTextField", ""].contains(name) else { return false }
        case .attributeUnsupported, .noValue: break
        default: return false
        }
        var protected: CFTypeRef?
        switch AXUIElementCopyAttributeValue(node, "AXProtectedContent" as CFString, &protected) {
        case .success: return protected as? Bool == false
        case .attributeUnsupported, .noValue: return true
        default: return false
        }
    }

    private static func position(_ node: AXUIElement) -> Double? {
        // AppKit scrollers expose a normalized AXValue without min/max.
        // Reject nonstandard ranges or errors while reading either bound.
        func bound(_ key: String, _ expected: Double) -> Bool {
            var result: CFTypeRef?
            switch AXUIElementCopyAttributeValue(node, key as CFString, &result) {
            case .success: return result as? Double == expected
            case .attributeUnsupported, .noValue: return true
            default: return false
            }
        }
        guard role(of: node) == kAXScrollBarRole,
              attribute(node, kAXOrientationAttribute) as? String == kAXVerticalOrientationValue,
              attribute(node, kAXEnabledAttribute) as? Bool == true, writable(node),
              bound(kAXMinValueAttribute, 0), bound(kAXMaxValueAttribute, 1),
              let value = attribute(node, kAXValueAttribute) as? Double, (0...1).contains(value) else { return nil }
        return value
    }

    private static func inspect(_ node: AXUIElement, role: String, local: CGRect,
                                window: AXUIElement) -> WindowInspection.Item? {
        let target = Target(window: window, node: node)
        switch role {
        case kAXCheckBoxRole:
            guard let value = attribute(node, kAXValueAttribute) as? NSNumber, value == 0 || value == 1,
                  let enabled = attribute(node, kAXEnabledAttribute) as? Bool else { return nil }
            var actions: CFArray?
            let canPress = enabled && AXUIElementCopyActionNames(node, &actions) == .success
                && (actions as? [String])?.contains(kAXPressAction) == true
            return .init(frame: local, state: .checkbox(value.boolValue), available: canPress, target: target)
        case kAXTextFieldRole, kAXTextAreaRole:
            guard plainText(node) else { return nil }
            return .init(frame: local, state: .text, available: true, target: target)
        case kAXScrollBarRole:
            guard let value = position(node) else { return nil }
            return .init(frame: local, state: .scroll(value), available: true, target: target)
        default: return nil
        }
    }

    static func inspectWindow(_ source: WindowSource, _ geometry: WindowGeometry) -> WindowInspection? {
        let deadline = ContinuousClock.now.advanced(by: .seconds(2))
        guard source.matchesCapture(geometry),
              let window = uniqueWindow(source.pid, geometry, deadline, strict: true),
              role(of: window) == kAXWindowRole else { return nil }
        var items = [WindowInspection.Item]()
        let roles = [kAXCheckBoxRole, kAXTextFieldRole, kAXTextAreaRole, kAXScrollBarRole]
        visit(window, pid: source.pid, until: deadline) { node, role, _ in
            guard items.count < 32, roles.contains(role),
                  let owner = attribute(node, kAXWindowAttribute), CFEqual(owner, window),
                  let rect = frame(of: node), geometry.screen.contains(rect) else { return }
            let local = rect.offsetBy(dx: -geometry.screen.minX, dy: -geometry.screen.minY)
            if let item = inspect(node, role: role, local: local, window: window) { items.append(item) }
        }
        guard !Task.isCancelled, ContinuousClock.now < deadline,
              let verified = uniqueWindow(source.pid, geometry, deadline, strict: true),
              CFEqual(verified, window), source.matchesCapture(geometry) else { return nil }
        return WindowInspection(source: source, geometry: geometry, items: items)
    }
}

extension MacControl {
    // Capture only a fingerprint of a selected field. Detect changes during
    // review or pause without retaining the original text in the request.
    static func fingerprint(_ item: WindowInspection.Item) async -> SHA256.Digest? {
        guard let node = item.target?.node, plainText(node),
              let text = attribute(node, kAXValueAttribute) as? String, text.utf8.count <= 65536 else { return nil }
        return SHA256.hash(data: Data(text.utf8))
    }

    private static func matches(_ item: WindowInspection.Item, _ value: String) -> Bool {
        switch item.state {
        case .checkbox(let checked): return checked == (value == "on")
        case .scroll(let position):
            guard let percentage = Double(value) else { return false }
            return abs(position * 100 - percentage) < 0.5
        case .text:
            guard let node = item.target?.node, plainText(node),
                  let actual = attribute(node, kAXValueAttribute) as? String else { return false }
            return actual.utf8.elementsEqual(value.utf8)
        }
    }

    static func apply(_ item: WindowInspection.Item, value: String, originalText: SHA256.Digest?,
                      source: WindowSource, geometry: WindowGeometry,
                      until deadline: ContinuousClock.Instant) async -> Workspace.ControlReply {
        guard let original = item.target, item.available, item.accepts(value) else { return .stale }
        func resolve() -> WindowInspection.Item? {
            guard !Task.isCancelled, ContinuousClock.now < deadline,
                  let match = inspectWindow(source, geometry)?.items.first(where: { $0.frame == item.frame }),
                  match.role == item.role, let fresh = match.target, CFEqual(original.window, fresh.window),
                  CFEqual(original.node, fresh.node), ContinuousClock.now < deadline else { return nil }
            return match
        }
        guard let fresh = resolve(), fresh.available, fresh.state == item.state,
              let node = fresh.target?.node else { return .stale }
        if item.role == .text {
            guard let originalText, await fingerprint(fresh) == originalText else { return .stale }
        }
        if matches(fresh, value) { return .verified }
        guard AXIsProcessTrusted(), source.matchesCapture(geometry), belongs(node, to: source.pid),
              let owner = attribute(node, kAXWindowAttribute), CFEqual(original.window, owner),
              frame(of: node) == item.frame.offsetBy(dx: geometry.screen.minX, dy: geometry.screen.minY),
              let role = role(of: node),
              let last = inspect(node, role: role, local: item.frame, window: original.window),
              last.available, last.state == item.state else { return .stale }
        if item.role == .text {
            guard let originalText, await fingerprint(last) == originalText else { return .stale }
        }
        guard !Task.isCancelled, ContinuousClock.now < deadline else { return .stale }
        switch item.state {
        case .checkbox:
            AXUIElementPerformAction(node, kAXPressAction as CFString)
        case .text:
            AXUIElementSetAttributeValue(node, kAXValueAttribute as CFString, value as CFString)
        case .scroll:
            guard let percent = Double(value) else { return .stale }
            AXUIElementSetAttributeValue(node, kAXValueAttribute as CFString, NSNumber(value: percent / 100))
        }
        // A timeout may mean the app received the change. Retry only the read.
        for _ in 0..<4 {
            if let result = resolve(), matches(result, value) { return .verified }
            do { try await Task.sleep(for: .milliseconds(80)) } catch { break }
        }
        return .uncertain
    }
}
