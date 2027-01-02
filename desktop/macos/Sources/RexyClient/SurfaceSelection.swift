#if canImport(CoreGraphics)
import CoreGraphics
#endif
import Foundation

/// A selection remembers both its source coordinates and the preview it was drawn on.
public struct SurfaceSelection: Sendable, Equatable, Codable {
    public enum Unit: String, Sendable, Codable {
        case css = "CSS px"
        case window = "pt"
    }

    public let unit: Unit
    public let tag: String
    public var webRole: String { Self.webRole(for: tag) }

    public var webTitle: String {
        if isRegion { return "Region · " + sourceDimensions(separator: " × ") }
        return webRole + (localLabel.map { " · " + $0 } ?? "")
    }

    static func webRole(for tag: String) -> String {
        switch tag {
        case "h1", "h2", "h3", "h4", "h5", "h6": "Heading"
        case "a": "Link"
        case "p": "Paragraph"
        case "img": "Image"
        case "div": "Container"
        case "nav": "Navigation"
        case "li": "List item"
        case "ul", "ol": "List"
        case "span", "strong", "em": "Text"
        default: tag.capitalized
        }
    }
    public private(set) var bounds: CGRect
    public let isRegion: Bool
    public private(set) var offset: CGSize
    public let sourceFrame: CGRect
    public var localLabel: String?
    /// Opaque identity in the inspector's isolated world. Never included in the annotation text.
    public var webTargetID: Int?
    /// The full source stays local. Only a deliberate replacement is added to the request.
    public var editableText: String?
    public private(set) var replacementText: String?
    /// Nil for older drafts and targets outside a supported page layout.
    public private(set) var makesRoom: Bool?

    public func movingNeighbors(_ enabled: Bool?) -> Self {
        var copy = self
        copy.makesRoom = unit == .css && !isRegion && offset != .zero ? enabled : nil
        return copy
    }

    public var hasChanges: Bool { offset != .zero || proposedSize != nil || replacementText != nil }

    public func replacingText(with text: String?) -> Self {
        guard let editableText, webTargetID != nil, unit == .css, !isRegion else { return self }
        var copy = self
        copy.replacementText = text == editableText ? nil : text
        return copy
    }

    public private(set) var proposedSize: CGSize?
    private let sourceSize: CGSize
    public private(set) var viewport: CGSize

    public init?(tag: String, geometry: [CGFloat], viewport: CGSize, offset: CGSize, retained: Bool = false) {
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
        guard retained || rect.intersects(CGRect(origin: .zero, size: viewport)) else { return nil }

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

    // A responsive layout can move the same DOM node to a different baseline.
    // Preserve the requested CSS delta, never the old screen coordinates.
    fileprivate func remeasured(using targets: [Int: Self]) -> Self? {
        guard let id = webTargetID, let fresh = targets[id], fresh.tag == tag,
              fresh.localLabel == localLabel, fresh.editableText == editableText else { return nil }
        return applyingChanges(to: fresh)
    }

    /// The caller has either verified the retained node or asked the user to confirm a new one.
    func applyingChanges(to target: Self) -> Self? {
        guard unit == .css, target.unit == .css, isRegion == target.isRegion,
              isRegion || target.webTargetID != nil,
              replacementText == nil || target.editableText != nil else { return nil }
        var fresh = target.original
        fresh.makesRoom = makesRoom
        fresh.proposedSize = proposedSize
        fresh.replacementText = replacementText
        fresh.offset = CGSize(width: sourceOffset.width * fresh.viewport.width / fresh.sourceSize.width,
                              height: sourceOffset.height * fresh.viewport.height / fresh.sourceSize.height)
        return fresh
    }

    public var original: Self {
        var value = self
        value.makesRoom = nil
        value.offset = .zero
        value.proposedSize = nil
        value.replacementText = nil
        return value
    }

    public func nudged(by units: CGSize) -> Self {
        moved(by: CGSize(width: units.width * viewport.width / sourceSize.width,
                         height: units.height * viewport.height / sourceSize.height))
    }

    public func moved(by delta: CGSize) -> Self {
        guard !isRegion, delta.width.isFinite, delta.height.isFinite else { return self }
        var copy = self
        let original = CGRect(origin: bounds.origin, size: destination.size)
        let clipped = original.intersection(CGRect(origin: .zero, size: viewport))
        // A retained move may still be visible after its original box scrolls out of view.
        let visible = clipped.isNull ? original : clipped
        copy.offset.width = min(max(offset.width + delta.width, -visible.minX), viewport.width - visible.maxX)
        copy.offset.height = min(max(offset.height + delta.height, -visible.minY), viewport.height - visible.maxY)
        return copy
    }

    public var isInViewport: Bool { CGRect(origin: .zero, size: viewport).intersects(destination) }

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
        let width: CGFloat = unit == .css ? 308 : 264
        let footprint = CGRect(x: (size.width - width) / 2, y: size.height - 74, width: width, height: 74)
        return destination.intersects(footprint) && destination.minY > 74
    }

    public var sourceOffset: CGSize {
        CGSize(width: (offset.width * sourceSize.width / viewport.width).rounded(),
               height: (offset.height * sourceSize.height / viewport.height).rounded())
    }

    public var delta: String {
        String(format: "(%.0f, %.0f)", sourceOffset.width, sourceOffset.height)
    }

    // A scaled preview can produce fractional source coordinates. Keep the label
    // and attached description in sync without rounding the stored rectangle.
    func sourceDimensions(separator: String) -> String {
        [sourceFrame.width, sourceFrame.height]
            .map { String(format: "%.0f", $0) }.joined(separator: separator)
    }

    public var summary: String { summary(includeProposal: true) }

    func summary(includeProposal: Bool) -> String {
        let frame = String(format: "%.0f, %.0f, ", sourceFrame.minX, sourceFrame.minY)
            + sourceDimensions(separator: ", ")
        let size = "\(Int(sourceSize.width)) × \(Int(sourceSize.height))"
        let target = isRegion ? "region" : "<\(tag)>"
        var move = ""
        if includeProposal && !isRegion {
            if sourceOffset != .zero { move = ". Proposed offset \(delta)" }
            if proposedSize != nil { move += ". Proposed size" + sizeDescription }
        }
        if unit == .window {
            return "Mac window \(tag) in \(size) pt · window x, y, width, height (\(frame))\(move) pt."
        }
        let spacing: String
        switch includeProposal ? makesRoom : nil {
        case true: spacing = " Make room by shifting neighboring items in the layout to avoid overlap."
        case false: spacing = " Move only this element, leaving neighboring items in place."
        case nil: spacing = ""
        }
        return "Web \(target) in \(size) · x, y, width, height (\(frame))\(move) CSS px." + spacing
    }
}

/// One history per frozen viewport. A new gesture discards the old redo branch.
public struct SelectionHistory {
    // A selection change is also undoable. Each step retains the complete
    // set of proposed web placements so changing focus cannot undo a move.
    private struct Step {
        var selection: SurfaceSelection?
        var placements: [Int: SurfaceSelection] = [:]

        mutating func resize(to size: CGSize) {
            selection = selection?.resized(to: size)
            placements = placements.compactMapValues { $0.resized(to: size) }
        }
    }

    private var step = Step()
    private var previous: [Step] = []
    private var next: [Step] = []
    public var current: SurfaceSelection? { step.selection }
    public var placements: [Int: SurfaceSelection] { step.placements }
    public var canUndo: Bool { !previous.isEmpty }
    public var canRedo: Bool { !next.isEmpty }

    public init() {}

    public mutating func resize(to size: CGSize) {
        step.resize(to: size)
        for index in previous.indices { previous[index].resize(to: size) }
        for index in next.indices { next[index].resize(to: size) }
    }

    /// Reflow is not an edit. Undo and redo must use the same new geometry.
    public func remeasured(using targets: [Int: SurfaceSelection]) -> Self? {
        // A missing node must not discard other placements or come back through undo.
        func refresh(_ step: Step) -> Step {
            let selected = step.selection?.remeasured(using: targets)
            return Step(selection: selected?.isInViewport == true ? selected : nil,
                 placements: step.placements.compactMapValues { $0.remeasured(using: targets) })
        }
        guard !targets.isEmpty else { return nil }
        var result = Self()
        result.step = refresh(step)
        result.previous = previous.map(refresh)
        result.next = next.map(refresh)
        return result
    }

    /// Visiting a note is navigation. Keep both gesture stacks and never
    /// replace a more recent placement with the geometry saved in a note.
    public mutating func focus(_ selection: SurfaceSelection) {
        step.selection = selection.webTargetID.flatMap { step.placements[$0] } ?? selection
    }

    public mutating func record(_ selection: SurfaceSelection) {
        guard selection != current else { return }
        previous.append(step)
        if previous.count > 100 { previous.removeFirst() }
        next.removeAll()
        step.selection = selection
        if let id = selection.webTargetID {
            step.placements[id] = selection.hasChanges ? selection : nil
        }
    }

    public mutating func undo() {
        guard let value = previous.popLast() else { return }
        next.append(step)
        step = value
    }

    public mutating func redo() {
        guard let value = next.popLast() else { return }
        previous.append(step)
        step = value
    }
}
