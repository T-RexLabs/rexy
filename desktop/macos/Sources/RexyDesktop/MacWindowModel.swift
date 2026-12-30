import AppKit
import ApplicationServices
import Observation
import RexyClient
import ScreenCaptureKit

@MainActor
@Observable
final class MacWindowModel: AnnotationSurface {
    private var capture: WindowCapture?
    private(set) var choices = [SCWindow]()
    private(set) var source: WindowSource?
    private(set) var geometry: WindowGeometry?
    private(set) var frame: WindowFrame? {
        didSet {
            if geometry != frame?.geometry { geometry = frame?.geometry }
        }
    }
    @ObservationIgnored private var latest: WindowFrame?
    private(set) var frozen = false
    private(set) var surfaceID = UUID()
    private(set) var hover: SurfaceSelection?
    private(set) var inspecting = false
    private(set) var controls: WindowControls?
    private(set) var inspectingControls = false
    private(set) var observation: WindowInspection?
    var control: WindowControlRequest?
    private(set) var selectedItems = [WindowInspection.Item]()
    var controlResult: String?
    @ObservationIgnored private var inspection: Task<Void, Never>?
    var history = SelectionHistory()
    var needsAccessibility = false
    var issue: String?
    var picking = false {
        didSet { cancelLookup() }
    }
    var tool = PickTool.select {
        didSet { cancelLookup() }
    }

    var active: Bool { capture != nil }
    var missedTarget: String { "No unique control here. Press R to draw a region." }

    func choose() {
        let session = WindowCapture()
        connect(session)
        session.choose()
    }

    func connect(_ session: WindowCapture) {
        stop()
        capture = session
        session.receive = { [weak self, weak session] event in
            guard let self, let session, self.capture === session else { return }
            switch event {
            case .choices(let list):
                self.choices = list
            case .sharing(let source):
                if self.source != nil {
                    self.latest = nil
                    self.resume()
                }
                self.choices = []
                self.source = source
            case .frame(let next):
                self.latest = next
                if self.inspectingControls && (!next.canMatchControls || self.geometry != next.geometry) {
                    self.resume()
                    self.issue = "The window changed. Inspect it again."
                } else if !self.frozen || self.control?.running == true { self.frame = next }
            case .ended(let reason):
                self.stop()
                self.issue = reason
            }
        }
    }

    func share(_ window: SCWindow) {
        guard choices.contains(where: { $0 === window }) else { return }
        capture?.start(window, filter: SCContentFilter(desktopIndependentWindow: window))
    }

    func stop() {
        guard active || issue != nil else { return }
        capture?.stop()
        capture = nil
        choices = []
        source = nil
        latest = nil
        resume()
    }

    func resume() {
        let uncertain = control?.inFlight == true
        let completed = control?.completed ?? 0
        control?.cancel()
        control = nil
        inspection?.cancel()
        inspection = nil
        inspecting = false
        controls = nil
        inspectingControls = false
        observation = nil
        selectedItems = []
        controlResult = nil
        frame = latest
        frozen = false
        surfaceID = UUID()
        picking = false
        history = SelectionHistory()
        needsAccessibility = false
        issue = nil
        if uncertain {
            issue = "Stopped. Check the original window to confirm the final state."
        } else if completed > 0 {
            issue = "Stopped after \(completed) verified step\(completed == 1 ? "" : "s"). Inspect again to continue."
        }
        tool = .select
    }

    func inspectControls(trusted: Bool = AXIsProcessTrusted(),
                           read: @escaping @Sendable (WindowSource, WindowGeometry) -> WindowInspection? = {
                               MacControl.inspectWindow($0, $1)
                           }) {
        guard !frozen, let source, let frame else { return }
        needsAccessibility = !trusted
        issue = nil
        guard trusted else { return }
        guard frame.canMatchControls, source.windowID != nil else {
            issue = "Couldn’t identify the window. Choose it again."
            return
        }
        controlResult = nil
        inspectingControls = true
        frozen = true
        let id = surfaceID
        let geometry = frame.geometry
        inspection = Task.detached(priority: .userInitiated) { [weak self] in
            var result = read(source, geometry)
            // AppKit can time out while the target builds its first AX tree.
            // Retry observation only. A second ambiguous result still fails closed.
            if result == nil && !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(150)) } catch { return }
                result = read(source, geometry)
            }
            guard !Task.isCancelled else { return }
            await self?.finishCheck(result, for: id)
        }
    }

    private func finishCheck(_ result: WindowInspection?, for id: UUID) {
        guard inspectingControls, id == surfaceID else { return }
        guard let result, result.generation == source?.generation,
              result.geometry == geometry, result.geometry == latest?.geometry else {
            resume()
            issue = "Rexy couldn’t match this preview to an accessible window. Inspect again or use Annotate to mark a region."
            return
        }
        guard !result.items.isEmpty else {
            resume()
            issue = "No supported controls found. Use Annotate to mark a region."
            return
        }
        observation = result
        inspection = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(30)) } catch { return }
            guard let self, self.control == nil, self.inspectingControls, self.surfaceID == id else { return }
            self.resume()
            self.issue = "Inspection expired. Inspect again to refresh the controls."
        }
    }

    func selectControl(_ id: UUID) {
        guard control == nil, inspectingControls, let observation, observation.generation == source?.generation else { return }
        issue = nil
        if let index = selectedItems.firstIndex(where: { $0.id == id }) {
            selectedItems.remove(at: index)
            return
        }
        guard let item = observation.items.first(where: { $0.id == id }), item.available else { return }
        guard selectedItems.count < 5 else { issue = "Select up to five controls."; return }
        selectedItems.append(item)
    }

    func annotate() {
        guard !inspectingControls else { return }
        freeze()
        picking = frozen
    }

    func freeze(trusted: Bool = AXIsProcessTrusted(),
                snapshot: @escaping @Sendable (pid_t, WindowGeometry) -> WindowControls? = {
                    MacControl.snapshot(pid: $0, geometry: $1)
                }) {
        guard !frozen, let frame, let source else { return }
        needsAccessibility = false
        frozen = true
        guard trusted, frame.canMatchControls else {
            tool = .region
            return
        }
        let id = surfaceID
        let geometry = frame.geometry
        let pid = source.pid
        inspecting = true
        inspection = Task.detached(priority: .userInitiated) { [weak self] in
            let result = snapshot(pid, geometry)
            guard !Task.isCancelled else { return }
            await self?.finishInspection(result, for: id)
        }
    }

    private func finishInspection(_ result: WindowControls?, for id: UUID) {
        guard surfaceID == id, frozen else { return }
        inspecting = false
        // The source may have moved during AX traversal. Never overlay conflicting geometry.
        guard let result, result.geometry == frame?.geometry, result.geometry == latest?.geometry,
              latest?.canMatchControls == true else {
            if tool == .select { tool = .region }
            return
        }
        controls = result
    }

    func enableControls() {
        let prompt = kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String
        guard AXIsProcessTrustedWithOptions([prompt: true] as CFDictionary) else {
            issue = "Allow Accessibility in System Settings → Privacy & Security, then resume and annotate again."
            return
        }
        // Never project a newly queried AX tree onto an older still.
        resume()
        annotate()
    }

    func sizeChanged(_ size: CGSize) {
        cancelLookup()
        history.resize(to: size)
    }

    func endHover() { if hover != nil { hover = nil } }
    func cancelLookup() { endHover() }

    func highlight(_ point: CGPoint, in viewport: CGSize) {
        guard picking, tool != .region else { return }
        let next = controls?.hit(point, in: viewport)
        if next != hover { hover = next }
    }

    func inspect(at point: CGPoint, in size: CGSize, region: CGRect?,
                 completion: @escaping (SurfaceSelection?) -> Void) {
        guard frozen, let frame else { return }
        if let region {
            completion(SurfaceSelection(region: region, viewport: size,
                                        sourceSize: frame.geometry.screen.size, unit: .window))
        } else if let control = controls?.hit(point, in: size) {
            completion(control)
        } else if tool == .comment {
            let mark = CGRect(x: point.x - 10, y: point.y - 10, width: 20, height: 20)
            completion(SurfaceSelection(region: mark, viewport: size,
                                        sourceSize: frame.geometry.screen.size, unit: .window))
        } else {
            completion(nil)
        }
    }

    func annotation(tabID: UUID, selection: SurfaceSelection) -> Annotation {
        Annotation(tabID: tabID, surfaceID: surfaceID, selection: selection, bundleID: source?.bundleID)
    }
}
