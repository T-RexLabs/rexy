import RexyClient
import SwiftUI

enum PickTool: String, CaseIterable {
    case select = "Select and move", comment = "Comment", region = "Draw region"

    var shortcut: String {
        switch self {
        case .select: "V"
        case .comment: "C"
        case .region: "R"
        }
    }

    var symbol: String {
        switch self {
        case .select: "cursorarrow"
        case .comment: "bubble.left"
        case .region: "viewfinder"
        }
    }
}

@MainActor
protocol AnnotationSurface: AnyObject {
    var surfaceID: UUID { get }
    var picking: Bool { get set }
    var tool: PickTool { get set }
    var history: SelectionHistory { get set }
    var hover: SurfaceSelection? { get }
    var issue: String? { get set }
    var missedTarget: String { get }

    func sizeChanged(_ size: CGSize)
    func endHover()
    func cancelLookup()
    func highlight(_ point: CGPoint, in viewport: CGSize)
    func inspect(at point: CGPoint, in size: CGSize, region: CGRect?,
                 completion: @escaping (SurfaceSelection?) -> Void)
    func annotation(tabID: UUID, selection: SurfaceSelection) -> Annotation
}

extension AnnotationSurface {
    func undo() {
        cancelLookup()
        history.undo()
    }

    func redo() {
        cancelLookup()
        history.redo()
    }

    func nudge(_ delta: CGSize) {
        guard let current = history.current else { return }
        cancelLookup()
        history.record(current.nudged(by: delta))
    }

    func pick(start: CGPoint, delta: CGSize, in viewport: CGSize, comment: @escaping (SurfaceSelection) -> Void) {
        guard picking else { return }
        cancelLookup()
        issue = nil
        let moved = hypot(delta.width, delta.height) >= 4
        if moved, tool == .select, let value = history.current, let corner = value.corner(at: start) {
            history.record(value.resize(corner: corner, by: delta))
            return
        }
        if moved, tool == .select, let value = history.current, !value.isRegion,
           value.destination.contains(start) {
            history.record(value.moved(by: delta))
            return
        }
        let region = tool == .region ? CGRect(origin: start, size: delta) : nil
        inspect(at: start, in: viewport, region: region) { [weak self] result in
            guard let self else { return }
            guard let result else {
                self.issue = region == nil ? self.missedTarget : "Draw a region at least 5 points wide and high."
                return
            }
            if self.tool == .select && moved {
                self.history.record(result.moved(by: delta))
            } else {
                self.history.record(result)
            }
            if self.tool != .select { comment(result) }
        }
    }
}
