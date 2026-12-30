import AppKit
import ApplicationServices
import Foundation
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
    // Retain immutable AX identities for comparison only. All reads and the
    // press use newly resolved elements on the same background task.
    struct Target: @unchecked Sendable {
        let window: AXUIElement
        let box: AXUIElement
    }

    static func checkboxes(_ source: WindowSource, _ geometry: WindowGeometry) -> WindowInspection? {
        let deadline = ContinuousClock.now.advanced(by: .seconds(2))
        guard source.matchesCapture(geometry),
              let window = uniqueWindow(source.pid, geometry, deadline, strict: true),
              role(of: window) == kAXWindowRole else { return nil }

        var boxes = [WindowInspection.Checkbox]()
        visit(window, pid: source.pid, until: deadline) { node, role, _ in
            guard role == kAXCheckBoxRole, boxes.count < 32,
                  let owner = attribute(node, kAXWindowAttribute), CFEqual(owner, window),
                  let rect = frame(of: node), geometry.screen.contains(rect),
                  let value = attribute(node, kAXValueAttribute) as? NSNumber,
                  value == 0 || value == 1,
                  let enabled = attribute(node, kAXEnabledAttribute) as? Bool else { return }
            var actions: CFArray?
            let canPress = enabled && AXUIElementCopyActionNames(node, &actions) == .success
                && (actions as? [String])?.contains(kAXPressAction) == true
            let local = rect.offsetBy(dx: -geometry.screen.minX, dy: -geometry.screen.minY)
            boxes.append(.init(frame: local, checked: value.boolValue, canPress: canPress,
                               target: Target(window: window, box: node)))
        }
        guard !Task.isCancelled, ContinuousClock.now < deadline,
              let verified = uniqueWindow(source.pid, geometry, deadline, strict: true),
              CFEqual(verified, window), source.matchesCapture(geometry) else { return nil }
        return WindowInspection(source: source, geometry: geometry, boxes: boxes)
    }
}

extension MacControl {
    static func setCheckbox(_ box: WindowInspection.Checkbox, checked: Bool, source: WindowSource,
                            geometry: WindowGeometry, until deadline: ContinuousClock.Instant) async -> Workspace.CheckboxStep {
        guard let original = box.target, box.canPress else { return .stale }
        func resolve() -> WindowInspection.Checkbox? {
            guard !Task.isCancelled, ContinuousClock.now < deadline,
                  let match = checkboxes(source, geometry)?.boxes.first(where: { $0.frame == box.frame }),
                  let fresh = match.target, CFEqual(original.window, fresh.window),
                  CFEqual(original.box, fresh.box), ContinuousClock.now < deadline else { return nil }
            return match
        }
        guard let fresh = resolve(), fresh.canPress, fresh.checked == box.checked,
              let node = fresh.target?.box else { return .stale }
        let success: Workspace.CheckboxStep = checked ? .on : .off
        if fresh.checked == checked { return success }
        guard AXIsProcessTrusted(), source.matchesCapture(geometry),
              role(of: node) == kAXCheckBoxRole,
              let owner = attribute(node, kAXWindowAttribute), CFEqual(original.window, owner),
              frame(of: node) == box.frame.offsetBy(dx: geometry.screen.minX, dy: geometry.screen.minY),
              attribute(node, kAXEnabledAttribute) as? Bool == true,
              attribute(node, kAXValueAttribute) as? NSNumber == NSNumber(value: box.checked),
              !Task.isCancelled, ContinuousClock.now < deadline else { return .stale }
        // A timeout may mean the app received the press. Retry only the read.
        AXUIElementPerformAction(node, kAXPressAction as CFString)
        for _ in 0..<4 {
            if let result = resolve(), result.checked == checked { return success }
            do { try await Task.sleep(for: .milliseconds(80)) } catch { break }
        }
        return .uncertain
    }
}
