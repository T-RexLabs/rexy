#if canImport(CoreGraphics)
import CoreGraphics
#endif
import Foundation

/// A selection remembers both its source coordinates and the preview it was drawn on.
public struct SurfaceSelection: Sendable, Equatable {
    public enum Unit: String, Sendable {
        case css = "CSS px"
        case window = "pt"
    }

    public let unit: Unit
    public let tag: String
    public private(set) var bounds: CGRect
    public let isRegion: Bool
    public private(set) var offset: CGSize
    public let sourceFrame: CGRect
    public var localLabel: String?
    public private(set) var proposedSize: CGSize?
    private let sourceSize: CGSize
    private var viewport: CGSize

    public init?(tag: String, geometry: [CGFloat], viewport: CGSize, offset: CGSize) {
        // DOM local names accepted by the inspector follow [a-z][a-z0-9-]{0,40}.
        let bytes = tag.utf8
        guard let first = bytes.first, (97...122).contains(first), bytes.count <= 41,
              bytes.dropFirst().allSatisfy({ (97...122).contains($0) || (48...57).contains($0) || $0 == 45 }),
              geometry.count == 6,
              geometry.allSatisfy({ $0.isFinite && abs($0) < 100_000_000 }),
              geometry[2] > 0, geometry[3] > 0, geometry[4] >= 1, geometry[5] >= 1,
              viewport.width >= 1, viewport.height >= 1,
              viewport.width.isFinite, viewport.height.isFinite,
              offset.width.isFinite, offset.height.isFinite else { return nil }

        let xScale = viewport.width / geometry[4]
        let yScale = viewport.height / geometry[5]
        let rect = CGRect(x: geometry[0] * xScale, y: geometry[1] * yScale,
                          width: geometry[2] * xScale, height: geometry[3] * yScale)
        guard rect.intersects(CGRect(origin: .zero, size: viewport)) else { return nil }

        unit = .css
        self.tag = tag
        self.viewport = viewport
        self.offset = offset
        bounds = rect
        sourceFrame = CGRect(x: geometry[0], y: geometry[1], width: geometry[2], height: geometry[3])
        sourceSize = CGSize(width: geometry[4], height: geometry[5])
        isRegion = false
    }

    /// Normalize reverse drags and clip them before converting to the page's coordinate system.
    public init?(region: CGRect, viewport: CGSize, sourceSize: CGSize, unit: Unit = .css) {
        let clipped = region.standardized.intersection(CGRect(origin: .zero, size: viewport))
        guard clipped.width >= 5, clipped.height >= 5,
              viewport.width.isFinite, viewport.height.isFinite,
              sourceSize.width >= 1, sourceSize.width < 100_000_000,
              sourceSize.height >= 1, sourceSize.height < 100_000_000 else { return nil }
        let x = sourceSize.width / viewport.width
        let y = sourceSize.height / viewport.height
        self.viewport = viewport
        self.sourceSize = sourceSize
        sourceFrame = CGRect(x: clipped.minX * x, y: clipped.minY * y,
                          width: clipped.width * x, height: clipped.height * y)
        self.unit = unit
        tag = "Region"
        bounds = clipped
        offset = .zero
        isRegion = true
    }

    /// Window control frames are already in top-left window points, independent of backing scale.
    public init?(control: WindowControl, windowSize: CGSize, viewport: CGSize) {
        guard windowSize.isUsable, viewport.isUsable,
              CGRect(origin: .zero, size: windowSize).contains(control.frame) else { return nil }
        unit = .window
        tag = control.role
        localLabel = control.localLabel
        sourceFrame = control.frame
        sourceSize = windowSize
        self.viewport = viewport
        bounds = control.frame.scaled(from: windowSize, to: viewport)
        offset = .zero
        isRegion = false
    }

    public func resized(to size: CGSize) -> Self {
        guard size.isUsable, viewport != size else { return self }
        var copy = self
        copy.bounds = sourceFrame.scaled(from: sourceSize, to: size)
        copy.offset = CGSize(width: offset.width * size.width / viewport.width,
                             height: offset.height * size.height / viewport.height)
        copy.viewport = size
        return copy
    }

    public func nudged(by units: CGSize) -> Self {
        moved(by: CGSize(width: units.width * viewport.width / sourceSize.width,
                         height: units.height * viewport.height / sourceSize.height))
    }

    public func moved(by delta: CGSize) -> Self {
        guard !isRegion, delta.width.isFinite, delta.height.isFinite else { return self }
        var copy = self
        let visible = CGRect(origin: bounds.origin, size: destination.size).intersection(CGRect(origin: .zero, size: viewport))
        copy.offset.width = min(max(offset.width + delta.width, -visible.minX), viewport.width - visible.maxX)
        copy.offset.height = min(max(offset.height + delta.height, -visible.minY), viewport.height - visible.maxY)
        return copy
    }

    public var destination: CGRect {
        var rect = bounds.offsetBy(dx: offset.width, dy: offset.height)
        if let proposedSize {
            rect.size = CGRect(origin: .zero, size: proposedSize).scaled(from: sourceSize, to: viewport).size
        }
        return rect
    }

    public func corner(at point: CGPoint) -> Int? {
        let rect = destination
        guard !isRegion, min(rect.width, rect.height) >= 12 else { return nil }
        return (0..<4).first { index in
            let x = index % 2 == 0 ? rect.minX : rect.maxX
            let y = index < 2 ? rect.minY : rect.maxY
            return abs(point.x - x) <= 6 && abs(point.y - y) <= 6
        }
    }

    public func resize(corner: Int, by delta: CGSize) -> Self {
        guard !isRegion, delta.width.isFinite, delta.height.isFinite else { return self }
        var copy = self
        let rect = destination
        let left = corner % 2 == 0
        let top = corner < 2
        let x1 = left ? min(rect.maxX - 6, max(0, rect.minX + delta.width)) : rect.minX
        let y1 = top ? min(rect.maxY - 6, max(0, rect.minY + delta.height)) : rect.minY
        let x2 = left ? rect.maxX : max(x1 + 6, min(viewport.width, rect.maxX + delta.width))
        let y2 = top ? rect.maxY : max(y1 + 6, min(viewport.height, rect.maxY + delta.height))
        copy.offset = CGSize(width: x1 - bounds.minX, height: y1 - bounds.minY)
        copy.proposedSize = CGSize(width: (x2 - x1) * sourceSize.width / viewport.width,
                                   height: (y2 - y1) * sourceSize.height / viewport.height)
        return copy
    }

    public var sizeDescription: String {
        guard let proposedSize else { return "" }
        return " → \(Int(proposedSize.width.rounded())) × \(Int(proposedSize.height.rounded()))"
    }

    public func gap(to other: Self) -> CGSize {
        let a = destination, b = other.destination
        let x = max(0, max(a.minX - b.maxX, b.minX - a.maxX))
        let y = max(0, max(a.minY - b.maxY, b.minY - a.maxY))
        return CGSize(width: (x * sourceSize.width / viewport.width).rounded(),
                      height: (y * sourceSize.height / viewport.height).rounded())
    }

    public func prefersTopPalette(in size: CGSize) -> Bool {
        let footprint = CGRect(x: (size.width - 240) / 2, y: size.height - 70, width: 240, height: 70)
        return destination.intersects(footprint) && destination.minY > 70
    }

    public var sourceOffset: CGSize {
        CGSize(width: (offset.width * sourceSize.width / viewport.width).rounded(),
               height: (offset.height * sourceSize.height / viewport.height).rounded())
    }

    public var delta: String {
        String(format: "(%.0f, %.0f)", sourceOffset.width, sourceOffset.height)
    }

    public var summary: String {
        let frame = [sourceFrame.minX, sourceFrame.minY, sourceFrame.width, sourceFrame.height]
            .map { String(format: "%.0f", $0) }.joined(separator: ", ")
        let size = "\(Int(sourceSize.width)) × \(Int(sourceSize.height))"
        let target = isRegion ? "region" : "<\(tag)>"
        let move = isRegion ? "" : ". Proposed offset \(delta)" + (proposedSize == nil ? "" : ". Proposed size" + sizeDescription)
        if unit == .window {
            return "Mac window \(tag) in \(size) pt · window x, y, width, height (\(frame))\(move) pt."
        }
        return "Web \(target) in \(size) · x, y, width, height (\(frame))\(move) CSS px."
    }
}

/// One history per frozen viewport. A new gesture discards the old redo branch.
public struct SelectionHistory {
    public private(set) var current: SurfaceSelection?
    private var previous: [SurfaceSelection?] = []
    private var next: [SurfaceSelection?] = []
    public var canUndo: Bool { !previous.isEmpty }
    public var canRedo: Bool { !next.isEmpty }

    public init() {}

    public mutating func resize(to size: CGSize) {
        current = current?.resized(to: size)
        previous = previous.map { $0?.resized(to: size) }
        next = next.map { $0?.resized(to: size) }
    }

    public mutating func record(_ selection: SurfaceSelection) {
        guard selection != current else { return }
        previous.append(current)
        if previous.count > 100 { previous.removeFirst() }
        next.removeAll()
        current = selection
    }

    public mutating func undo() {
        guard let value = previous.popLast() else { return }
        next.append(current)
        current = value
    }

    public mutating func redo() {
        guard let value = next.popLast() else { return }
        previous.append(current)
        current = value
    }
}
