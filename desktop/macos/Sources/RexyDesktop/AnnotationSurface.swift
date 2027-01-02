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

    @ViewBuilder var icon: some View {
        switch self {
        case .select:
            Path { path in
                path.move(to: CGPoint(x: 2, y: 2))
                path.addLine(to: CGPoint(x: 15, y: 7.5))
                path.addLine(to: CGPoint(x: 9, y: 9))
                path.addLine(to: CGPoint(x: 7.5, y: 15))
                path.closeSubpath()
            }
            .stroke(style: StrokeStyle(lineWidth: 1.4, lineJoin: .round))
            .frame(width: 18, height: 18)
        case .comment: Image(systemName: "bubble.left")
        case .region:
            RoundedRectangle(cornerRadius: 2)
                .stroke(style: StrokeStyle(lineWidth: 1.3, lineCap: .round, dash: [5, 8.15], dashPhase: 2.5))
                .frame(width: 14, height: 14)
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

    func movementOrigin(_ value: SurfaceSelection) -> SurfaceSelection
    func prepareMove(_ value: SurfaceSelection) -> SurfaceSelection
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

    func movementOrigin(_ value: SurfaceSelection) -> SurfaceSelection { value }
    func prepareMove(_ value: SurfaceSelection) -> SurfaceSelection { value }

    func nudge(_ delta: CGSize) {
        guard let current = history.current else { return }
        cancelLookup()
        history.record(prepareMove(movementOrigin(current).nudged(by: delta)))
    }

    func pick(start: CGPoint, delta: CGSize, in viewport: CGSize,
              onMove: ((SurfaceSelection) -> Void)? = nil, comment: @escaping (SurfaceSelection) -> Void) {
        guard picking else { return }
        cancelLookup()
        issue = nil
        let moved = hypot(delta.width, delta.height) >= 4
        if moved, tool == .select, let value = history.current.map(movementOrigin), let corner = value.corner(at: start) {
            let resized = value.resize(corner: corner, by: delta)
            history.record(resized)
            onMove?(resized)
            return
        }
        if moved, tool == .select, let value = history.current.map(movementOrigin), !value.isRegion,
           value.destination.contains(start) {
            let changed = prepareMove(value.moved(by: delta))
            history.record(changed)
            onMove?(changed)
            return
        }
        let region = tool == .region ? CGRect(origin: start, size: delta) : nil
        inspect(at: start, in: viewport, region: region) { [weak self] result in
            guard let self else { return }
            guard let result else {
                if self.issue == nil {
                    self.issue = region == nil ? self.missedTarget : "Draw a region at least 5 points wide and high."
                }
                return
            }
            if self.tool == .select && moved {
                let changed = self.prepareMove(self.movementOrigin(result).moved(by: delta))
                self.history.record(changed)
                onMove?(changed)
            } else {
                self.history.record(result)
            }
            if self.tool != .select { comment(result) }
        }
    }
}
