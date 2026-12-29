import Observation
import RexyClient
import SwiftUI

/// The page owns an unfinished edit. Nothing enters the message until Save or Preview.
@Observable
final class WebNoteDraft: Identifiable {
    let pin: Annotation
    let editingText: Bool
    let initial: String
    var value: String

    init(_ pin: Annotation, editingText: Bool) {
        self.pin = pin
        self.editingText = editingText
        let text = pin.selection?.replacementText ?? pin.selection?.editableText
        initial = editingText ? text ?? "" : pin.note
        value = initial
    }

    func proposal(for target: SurfaceSelection) -> Annotation? {
        guard let original = pin.selection, original.webTargetID == target.webTargetID,
              original.tag == target.tag, original.localLabel == target.localLabel, original.editableText == target.editableText,
              original.webTargetID != nil || original == target else { return nil }
        var result = pin
        if editingText {
            guard target.editableText != nil else { return nil }
            result.updatePlacement(target.replacingText(with: value))
        } else {
            result.updatePlacement(target)
            result.note = value
        }
        return result
    }
}

/// All frames are local to the preview, including on constrained and zoomed pages.
enum AnnotationPlacement {
    static func origin(for card: CGSize, near target: CGRect, in size: CGSize,
                       avoiding controls: [CGRect], neighbors: [CGRect], below: Bool) -> CGPoint {
        let above = target.minY - card.height - 10
        let under = target.maxY + 10
        var candidates: [CGPoint] = []
        for y in below ? [under, above] : [above, under] {
            for x in [target.minX, target.maxX - card.width, target.midX - card.width / 2] {
                candidates.append(CGPoint(x: x, y: y))
            }
        }
        for x in [target.maxX + 12, target.minX - card.width - 12] {
            candidates.append(CGPoint(x: x, y: target.midY - card.height / 2))
        }
        var best = CGPoint.zero
        var cost = CGFloat.infinity
        for anchor in candidates {
            let origin = CGPoint(x: max(6, min(anchor.x, size.width - card.width - 6)),
                                 y: max(6, min(anchor.y, size.height - card.height - 6)))
            let box = CGRect(origin: origin, size: card).insetBy(dx: -3, dy: -3)
            func overlap(_ rect: CGRect) -> CGFloat {
                let common = rect.intersection(box)
                return common.isNull ? 0 : common.width * common.height
            }
            var score = overlap(target) * 20 + abs(anchor.x - origin.x) + abs(anchor.y - origin.y)
            for control in controls { score += overlap(control) * 16 }
            for other in neighbors { score += overlap(other) }
            if score < cost { cost = score; best = origin }
        }
        return best
    }
}
