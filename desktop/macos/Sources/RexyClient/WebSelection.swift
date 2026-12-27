#if canImport(CoreGraphics)
import CoreGraphics
#endif
import Foundation

/// WebKit reports CSS pixels. The overlay and pointer use local view points.
public struct WebSelection: Sendable {
    public let bounds: CGRect
    public let offset: CGSize
    public let summary: String

    public init?(tag: String, geometry: [CGFloat], viewport: CGSize, offset: CGSize) {
        guard tag.range(of: "^[a-z][a-z0-9-]{0,40}$", options: .regularExpression) != nil,
              geometry.count == 6,
              geometry.allSatisfy({ $0.isFinite && abs($0) < 100_000_000 }),
              geometry[2] > 0, geometry[3] > 0, geometry[4] >= 1, geometry[5] >= 1,
              viewport.width >= 1, viewport.height >= 1,
              offset.width.isFinite, offset.height.isFinite else { return nil }

        let xScale = viewport.width / geometry[4]
        let yScale = viewport.height / geometry[5]
        let rect = CGRect(x: geometry[0] * xScale, y: geometry[1] * yScale,
                          width: geometry[2] * xScale, height: geometry[3] * yScale)
        guard rect.intersects(CGRect(origin: .zero, size: viewport)) else { return nil }

        bounds = rect
        self.offset = offset
        let frame = geometry.prefix(4).map { String(Int($0.rounded())) }.joined(separator: ", ")
        let size = "\(Int(geometry[4])) × \(Int(geometry[5]))"
        let move = String(format: "Proposed offset (%.0f, %.0f)", offset.width / xScale, offset.height / yScale)
        summary = "Web <\(tag)> in \(size) · x, y, width, height (\(frame)). \(move) CSS px."
    }
}
