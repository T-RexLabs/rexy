#if canImport(CoreGraphics)
import CoreGraphics
#endif
import Foundation

/// WebKit reports CSS pixels. The overlay and pointer use local view points.
public struct WebSelection: Sendable, Equatable {
    public let tag: String
    public let bounds: CGRect
    public let isRegion: Bool
    public private(set) var offset: CGSize
    private let cssFrame: CGRect
    private let cssSize: CGSize
    private let viewport: CGSize

    public init?(tag: String, geometry: [CGFloat], viewport: CGSize, offset: CGSize) {
        guard tag.range(of: "^[a-z][a-z0-9-]{0,40}\\z", options: .regularExpression) != nil,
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

        self.tag = tag
        self.viewport = viewport
        self.offset = offset
        bounds = rect
        cssFrame = CGRect(x: geometry[0], y: geometry[1], width: geometry[2], height: geometry[3])
        cssSize = CGSize(width: geometry[4], height: geometry[5])
        isRegion = false
    }

    /// Normalize reverse drags and clip them before converting to the page's coordinate system.
    public init?(region: CGRect, viewport: CGSize, cssSize: CGSize) {
        let clipped = region.standardized.intersection(CGRect(origin: .zero, size: viewport))
        guard clipped.width >= 5, clipped.height >= 5,
              viewport.width.isFinite, viewport.height.isFinite,
              cssSize.width >= 1, cssSize.width < 100_000_000,
              cssSize.height >= 1, cssSize.height < 100_000_000 else { return nil }
        let x = cssSize.width / viewport.width
        let y = cssSize.height / viewport.height
        self.viewport = viewport
        self.cssSize = cssSize
        cssFrame = CGRect(x: clipped.minX * x, y: clipped.minY * y,
                          width: clipped.width * x, height: clipped.height * y)
        tag = "Region"
        bounds = clipped
        offset = .zero
        isRegion = true
    }

    public func moved(by delta: CGSize) -> Self {
        guard !isRegion, delta.width.isFinite, delta.height.isFinite else { return self }
        var copy = self
        let visible = bounds.intersection(CGRect(origin: .zero, size: viewport))
        copy.offset.width = min(max(offset.width + delta.width, -visible.minX), viewport.width - visible.maxX)
        copy.offset.height = min(max(offset.height + delta.height, -visible.minY), viewport.height - visible.maxY)
        return copy
    }

    public var destination: CGRect {
        bounds.offsetBy(dx: offset.width, dy: offset.height)
    }

    public var cssOffset: CGSize {
        CGSize(width: (offset.width * cssSize.width / viewport.width).rounded(),
               height: (offset.height * cssSize.height / viewport.height).rounded())
    }

    public var delta: String {
        String(format: "(%.0f, %.0f)", cssOffset.width, cssOffset.height)
    }

    public var summary: String {
        let frame = [cssFrame.minX, cssFrame.minY, cssFrame.width, cssFrame.height]
            .map { String(format: "%.0f", $0) }.joined(separator: ", ")
        let size = "\(Int(cssSize.width)) × \(Int(cssSize.height))"
        let target = isRegion ? "region" : "<\(tag)>"
        let move = isRegion ? "" : ". Proposed offset \(delta)"
        return "Web \(target) in \(size) · x, y, width, height (\(frame))\(move) CSS px."
    }
}

/// One history per frozen viewport. A new gesture discards the old redo branch.
public struct SelectionHistory {
    public private(set) var current: WebSelection?
    private var previous: [WebSelection?] = []
    private var next: [WebSelection?] = []
    public var canUndo: Bool { !previous.isEmpty }
    public var canRedo: Bool { !next.isEmpty }

    public init() {}

    public mutating func record(_ selection: WebSelection) {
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
