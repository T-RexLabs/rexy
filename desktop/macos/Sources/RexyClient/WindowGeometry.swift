#if canImport(CoreGraphics)
import CoreGraphics
#endif
import Foundation

extension CGSize {
    var isUsable: Bool {
        width >= 1 && height >= 1 && width < 100_000 && height < 100_000
    }
}

extension CGRect {
    func scaled(from source: CGSize, to target: CGSize) -> CGRect {
        let x = target.width / source.width
        let y = target.height / source.height
        return CGRect(x: minX * x, y: minY * y, width: width * x, height: height * y)
    }
}

/// ScreenCaptureKit and AX both use a top-left origin, including negative display coordinates.
public struct WindowGeometry: Equatable, Sendable {
    public let screen: CGRect

    public init?(_ screen: CGRect) {
        guard screen.size.isUsable, screen.minX.isFinite, screen.minY.isFinite else { return nil }
        self.screen = screen
    }

    public func fitted(in available: CGSize) -> CGSize {
        guard available.isUsable else { return .zero }
        let scale = min(available.width / screen.width, available.height / screen.height)
        return CGSize(width: screen.width * scale, height: screen.height * scale)
    }

    /// Reject ambiguous AX windows rather than guessing which overlapping sibling was shared.
    public func uniqueMatch(_ frames: [CGRect]) -> Int? {
        let matches = frames.indices.filter { index in
            let frame = frames[index]
            return abs(frame.minX - screen.minX) <= 2 && abs(frame.minY - screen.minY) <= 2
                && abs(frame.width - screen.width) <= 2 && abs(frame.height - screen.height) <= 2
        }
        return matches.count == 1 ? matches.first : nil
    }

    public func control(role: String, screenFrame: CGRect, depth: Int) -> WindowControl? {
        guard role.range(of: "^AX[A-Za-z0-9]{1,60}\\z", options: .regularExpression) != nil,
              role != "AXSecureTextField", screenFrame.size.isUsable,
              screenFrame.origin.x.isFinite, screenFrame.origin.y.isFinite else { return nil }
        let clipped = screenFrame.intersection(screen)
        guard clipped.size.isUsable else { return nil }
        let local = clipped.offsetBy(dx: -screen.minX, dy: -screen.minY)
        return WindowControl(role: role, frame: local, depth: depth)
    }
}

public struct WindowControl: Equatable, Sendable {
    public let role: String
    public var localLabel: String? = nil
    public let frame: CGRect
    let depth: Int
}

/// Only a frozen, value-free projection crosses from the AX queue into the annotation canvas.
public struct WindowControls: Sendable {
    public let geometry: WindowGeometry
    public let elements: [WindowControl]
    // Index the immutable AX snapshot once. Spanning controls appear in every band they cover.
    private let bands: [[Int]]
    private let bandHeight: CGFloat

    public init(geometry: WindowGeometry, elements: [WindowControl]) {
        self.geometry = geometry
        self.elements = elements
        let count = min(24, max(1, elements.count / 20))
        let step = geometry.screen.height / CGFloat(count)
        var buckets = Array(repeating: [Int](), count: count)
        for (index, control) in elements.enumerated() {
            let first = max(0, Int(control.frame.minY / step))
            let last = min(count - 1, Int(control.frame.maxY / step))
            guard first <= last else { continue }
            for band in first...last { buckets[band].append(index) }
        }
        bands = buckets
        bandHeight = step
    }

    public func hit(_ point: CGPoint, in viewport: CGSize) -> SurfaceSelection? {
        guard viewport.isUsable else { return nil }
        let size = geometry.screen.size
        let local = CGPoint(x: point.x * size.width / viewport.width,
                            y: point.y * size.height / viewport.height)
        guard CGRect(origin: .zero, size: size).contains(local) else { return nil }
        let band = min(bands.count - 1, Int(local.y / bandHeight))
        var best: WindowControl?
        var tied = false
        for index in bands[band] {
            let control = elements[index]
            guard control.frame.contains(local) else { continue }
            if let current = best, control.depth <= current.depth {
                if control.depth == current.depth { tied = true }
            } else {
                best = control
                tied = false
            }
        }
        guard !tied, let target = best else { return nil }
        return SurfaceSelection(control: target, windowSize: size, viewport: viewport)
    }
}
