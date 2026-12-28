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
    public let frame: CGRect
    let depth: Int
}

/// Only a frozen, value-free projection crosses from the AX queue into the annotation canvas.
public struct WindowControls: Sendable {
    public let geometry: WindowGeometry
    public let elements: [WindowControl]

    public init(geometry: WindowGeometry, elements: [WindowControl]) {
        self.geometry = geometry
        self.elements = elements
    }

    public func hit(_ point: CGPoint, in viewport: CGSize) -> SurfaceSelection? {
        guard viewport.isUsable else { return nil }
        let size = geometry.screen.size
        let local = CGPoint(x: point.x * size.width / viewport.width,
                            y: point.y * size.height / viewport.height)
        let candidates = elements.filter { $0.frame.contains(local) }
        guard let deepest = candidates.map(\.depth).max() else { return nil }
        let targets = candidates.filter { $0.depth == deepest }
        guard targets.count == 1, let target = targets.first else { return nil }
        return SurfaceSelection(control: target, windowSize: size, viewport: viewport)
    }
}
