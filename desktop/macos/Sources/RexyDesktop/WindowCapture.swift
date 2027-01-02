import AppKit
import CoreImage
import RexyClient
import ScreenCaptureKit

struct WindowSource: Sendable {
    let pid: pid_t
    let bundleID: String
    let name: String
    let generation = UUID()
    let windowID: CGWindowID?
    let process: NSRunningApplication?

    init(pid: pid_t, bundleID: String, name: String, windowID: CGWindowID? = nil,
         process: NSRunningApplication? = nil) {
        self.pid = pid
        self.bundleID = bundleID
        self.name = name
        self.windowID = windowID
        self.process = process
    }
}

struct WindowFrame {
    let image: CGImage
    let geometry: WindowGeometry
    let canMatchControls: Bool
}

/// One explicit picker request and at most one video stream. Stop detaches all callbacks.
@MainActor
final class WindowCapture {
    enum Event {
        case choices([SCWindow])
        case sharing(WindowSource)
        case frame(WindowFrame)
        case ended(String?)
    }

    var receive: ((Event) -> Void)?
    private var observer: WindowPickerObserver?
    private var stream: SCStream?
    private var output: WindowOutput?

    func choose() {
        if #available(macOS 15.2, *) {
            let picker = SCContentSharingPicker.shared
            var config = SCContentSharingPickerConfiguration()
            config.allowedPickerModes = [.singleWindow]
            config.allowsChangingSelectedContent = false
            if let id = Bundle.main.bundleIdentifier { config.excludedBundleIDs = [id] }
            picker.defaultConfiguration = config
            let observer = WindowPickerObserver { [weak self] filter, error in
                guard let self, self.receive != nil, self.stream == nil else { return }
                guard let filter else {
                    self.receive?(.ended(error))
                    return
                }
                guard filter.style == .window, filter.includedWindows.count == 1,
                      let window = filter.includedWindows.first else {
                    self.receive?(.ended("Choose a single app window."))
                    return
                }
                self.start(window, filter: filter)
            }
            self.observer = observer
            picker.add(observer)
            picker.isActive = true
            picker.present(using: .window)
        } else {
            // Older filters don't expose the owning process needed for window-scoped AX.
            Task { [weak self] in
                do {
                    let content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true)
                    let windows = content.windows.filter {
                        $0.windowLayer == 0 && Self.canShare($0)
                    }
                    self?.receive?(windows.isEmpty ? .ended("No visible app windows found.") : .choices(windows))
                } catch {
                    self?.receive?(.ended("Allow screen recording in System Settings → Privacy & Security, then retry."))
                }
            }
        }
    }

    private static func canShare(_ window: SCWindow) -> Bool {
        guard let app = window.owningApplication else { return false }
        return app.processID > 0 && app.processID != getpid() && WindowGeometry(window.frame) != nil
    }

    func start(_ window: SCWindow, filter: SCContentFilter) {
        guard receive != nil, stream == nil else { return }
        guard Self.canShare(window), let app = window.owningApplication else {
            receive?(.ended("Choose a window from another app."))
            return
        }
        let config = SCStreamConfiguration()
        let frame = window.frame
        let scale = min(max(CGFloat(filter.pointPixelScale), 1), 2048 / max(frame.width, frame.height))
        config.width = max(2, Int((frame.width * scale).rounded()))
        config.height = max(2, Int((frame.height * scale).rounded()))
        config.minimumFrameInterval = CMTime(value: 1, timescale: 12)
        config.queueDepth = 3
        config.capturesAudio = false
        config.showsCursor = false
        config.ignoreShadowsSingleWindow = true
        if #available(macOS 14.2, *) { config.includeChildWindows = false }
        config.pixelFormat = kCVPixelFormatType_32BGRA
        // The view restores the current window aspect from each frame's screenRect.
        config.scalesToFit = true
        config.preservesAspectRatio = false

        let sink = WindowOutput(initial: frame) { [weak self] event in self?.receive?(event) }
        let stream = SCStream(filter: filter, configuration: config, delegate: sink)
        do {
            try stream.addStreamOutput(sink, type: .screen, sampleHandlerQueue: sink.queue)
        } catch {
            receive?(.ended("Couldn’t open the window preview. Choose another window."))
            return
        }
        self.output = sink
        self.stream = stream
        let process = NSRunningApplication(processIdentifier: app.processID)
        receive?(.sharing(WindowSource(pid: app.processID, bundleID: app.bundleIdentifier, name: app.applicationName,
                                       windowID: window.windowID, process: process)))
        Task { @MainActor [weak self] in
            guard self?.stream === stream else { return }
            do {
                try await stream.startCapture()
                if self?.stream !== stream { try? await stream.stopCapture() }
            } catch {
                if self?.stream === stream {
                    self?.receive?(.ended("Couldn’t start sharing. Choose the window again."))
                }
            }
        }
    }

    func stop() {
        receive = nil
        if let observer {
            let picker = SCContentSharingPicker.shared
            picker.remove(observer)
            picker.isActive = false
            self.observer = nil
        }
        if let output { try? stream?.removeStreamOutput(output, type: .screen) }
        stream?.stopCapture(completionHandler: nil)
        stream = nil
        output = nil
    }
}

private final class WindowPickerObserver: NSObject, SCContentSharingPickerObserver {
    let result: @MainActor (SCContentFilter?, String?) -> Void

    init(result: @escaping @MainActor (SCContentFilter?, String?) -> Void) {
        self.result = result
    }

    func contentSharingPicker(_ picker: SCContentSharingPicker, didCancelFor stream: SCStream?) {
        guard stream == nil else { return }
        Task { @MainActor in result(nil, nil) }
    }

    func contentSharingPicker(_ picker: SCContentSharingPicker, didUpdateWith filter: SCContentFilter,
                              for stream: SCStream?) {
        guard stream == nil else { return }
        Task { @MainActor in result(filter, nil) }
    }

    func contentSharingPickerStartDidFailWithError(_ error: Error) {
        Task { @MainActor in result(nil, "The window picker couldn’t start. Try again.") }
    }
}

private final class WindowOutput: NSObject, SCStreamOutput, SCStreamDelegate {
    let queue = DispatchQueue(label: "Rexy.window.frames", qos: .userInitiated)
    private let context = CIContext()
    private let initial: CGRect
    private let deliver: @MainActor (WindowCapture.Event) -> Void
    private let pending = DispatchSemaphore(value: 1)

    init(initial: CGRect, deliver: @escaping @MainActor (WindowCapture.Event) -> Void) {
        self.initial = initial
        self.deliver = deliver
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        Task { @MainActor in deliver(.ended("Window sharing ended. Choose a window to reconnect.")) }
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .screen, sample.isValid,
              let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false)
                as? [[SCStreamFrameInfo: Any]], let info = attachments.first,
              let raw = info[.status] as? Int, let status = SCFrameStatus(rawValue: raw) else { return }
        switch status {
        case .blank, .suspended, .stopped:
            Task { @MainActor in deliver(.ended("Window unavailable. Restore it and choose it again.")) }
            return
        case .started, .complete: break
        default: return
        }
        // Never queue a backlog of frames while the main thread is busy.
        guard let buffer = sample.imageBuffer, pending.wait(timeout: .now()) == .success else { return }
        let rect = info[.screenRect] as? CGRect ?? (info[.screenRect] as? NSDictionary).flatMap {
            CGRect(dictionaryRepresentation: $0 as CFDictionary)
        }
        let pixels = CIImage(cvPixelBuffer: buffer)
        guard let geometry = WindowGeometry(rect ?? initial),
              let image = context.createCGImage(pixels, from: pixels.extent) else {
            pending.signal()
            return
        }
        let frame = WindowFrame(image: image, geometry: geometry, canMatchControls: rect != nil)
        DispatchQueue.main.async { [deliver, pending] in
            deliver(.frame(frame))
            pending.signal()
        }
    }
}
