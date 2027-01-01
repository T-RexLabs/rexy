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

struct WebAnnotationOverlay: View {
    @EnvironmentObject private var model: DesktopModel
    let browser: BrowserModel
    let size: CGSize
    let selected: SurfaceSelection?
    let rendered: [Int: CGRect]
    @State private var hovered: SurfaceSelection?
    @State private var card = CGSize(width: 264, height: 58)

    var body: some View {
        let hover = browser.hover
        let target = hover == hovered ? hover ?? selected : selected
        ZStack(alignment: .topLeading) {
            if let editor = browser.noteEditor, let selected {
                Color.clear.contentShape(Rectangle()).onTapGesture {
                    browser.dismissNote()
                }
                positioned(selected, appearance: browser.layout?.appearance, editing: true) {
                    WebNoteEditor(browser: browser, editor: editor, target: selected)
                        .id(editor.id)
                }
            } else if let target, !target.isRegion, !model.review.showingDraft,
                      let appearance = target.webTargetID == nil ? browser.hoverAppearance : browser.layout?.appearance {
                positioned(target, appearance: appearance, editing: false) {
                    ElementCard(target: target, style: appearance, frame: frame(target))
                }
                .allowsHitTesting(false)
                .accessibilityHidden(target.webTargetID == nil)
            }
        }
        .frame(width: size.width, height: size.height, alignment: .topLeading)
        .allowsHitTesting(browser.noteEditor != nil)
        .task(id: hover) {
            hovered = nil
            guard let hover else { return }
            try? await Task.sleep(for: .milliseconds(230))
            if !Task.isCancelled { hovered = hover }
        }
    }

    private func frame(_ target: SurfaceSelection) -> CGRect {
        target.webTargetID.flatMap { rendered[$0] } ?? target.destination
    }

    private func positioned<Content: View>(_ target: SurfaceSelection, appearance: WebAppearance?,
                                            editing: Bool, @ViewBuilder content: () -> Content) -> some View {
        let rect = frame(target)
        let side = max(rect.minX, size.width - rect.maxX) - 22
        let width = min(max(1, size.width - 14), editing ? (side >= 235 ? min(284, side) : 284) : 264)
        let pins = AnnotationPin.layout(model.annotations, on: browser.surfaceID, size: size,
                                        selected: selected, rendered: rendered)
        var controls = pins.map { CGRect(x: $0.center.x - 14, y: $0.center.y - 14, width: 28, height: 28) }
        if !editing {
            let top = selected?.prefersTopPalette(in: size) == true
            controls.append(CGRect(x: size.width / 2 - 154, y: top ? 22 : size.height - 72, width: 308, height: 50))
            controls.append(CGRect(x: rect.maxX - 16, y: rect.maxY + 6, width: 32, height: 32))
        }
        let neighbors = (appearance?.nearby ?? []).compactMap { box -> CGRect? in
            guard box.count == 4 else { return nil }
            return CGRect(x: box[0]*size.width, y: box[1]*size.height, width: box[2]*size.width, height: box[3]*size.height)
        }
        let origin = AnnotationPlacement.origin(for: card, near: rect, in: size, avoiding: controls,
                                                 neighbors: neighbors, below: editing)
        return content()
            .padding(10)
            .frame(width: width)
            .fixedSize(horizontal: false, vertical: true)
            .background(FlightDeck.field.opacity(0.98), in: RoundedRectangle(cornerRadius: 11))
            .overlay(RoundedRectangle(cornerRadius: 11).strokeBorder(FlightDeck.line.opacity(0.38)))
            .shadow(color: .black.opacity(0.24), radius: 8, y: 3)
            .background {
                GeometryReader { proxy in
                    Color.clear.onChange(of: proxy.size, initial: true) { card = proxy.size }
                }
            }
            .offset(x: origin.x, y: origin.y)
    }
}

private struct ElementCard: View {
    let target: SurfaceSelection
    let style: WebAppearance
    let frame: CGRect

    var body: some View {
        let width = Int((target.sourceFrame.width * frame.width / target.bounds.width).rounded())
        let height = Int((target.sourceFrame.height * frame.height / target.bounds.height).rounded())
        VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 6) {
                Text(target.webRole).fontWeight(.semibold)
                if target.webRole.lowercased() != target.tag {
                    Text(target.tag).font(FlightDeck.TypeScale.code).foregroundStyle(FlightDeck.accent)
                }
                Spacer(minLength: 3)
                Text(verbatim: "\(width) × \(height)").monospacedDigit().layoutPriority(1)
            }
            HStack(spacing: 5) {
                if style.display.contains("flex") || style.display.contains("grid") {
                    Text(style.display.contains("flex") ? "Flex \(style.direction)" : "Grid")
                    Spacer(minLength: 3)
                    Text("Gap \(style.gap)")
                } else {
                    Text(verbatim: style.family).truncationMode(.tail)
                    Text(verbatim: "· \(style.size)").layoutPriority(2)
                    Spacer(minLength: 3)
                    if style.color.hasPrefix("#"), let rgb = UInt32(style.color.dropFirst(), radix: 16) {
                        RoundedRectangle(cornerRadius: 2)
                            .fill(Color(red: Double(rgb >> 16) / 255, green: Double((rgb >> 8) & 255) / 255,
                                        blue: Double(rgb & 255) / 255))
                            .overlay(RoundedRectangle(cornerRadius: 2).strokeBorder(Color.white.opacity(0.4)))
                            .frame(width: 10, height: 10)
                    }
                    Text(verbatim: style.color).layoutPriority(1)
                }
            }
            .foregroundStyle(FlightDeck.muted)
        }
        .font(FlightDeck.TypeScale.secondary).lineLimit(1)
        .accessibilityElement(children: .combine)
    }
}

private struct WebNoteEditor: View {
    @EnvironmentObject private var model: DesktopModel
    let browser: BrowserModel
    @Bindable var editor: WebNoteDraft
    let target: SurfaceSelection
    @FocusState private var focused: Bool

    var body: some View {
        let saved = model.annotations.contains { $0.id == editor.pin.id }
        let proposal = editor.proposal(for: target)
        let empty = editor.value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        VStack(alignment: .leading, spacing: 8) {
            if editor.editingText {
                Text("Edit \(target.webRole.lowercased())").font(FlightDeck.TypeScale.label)
            }
            ConversationField(prompt: editor.editingText ? "Replacement text" : "What should change?", text: $editor.value)
                .lineLimit(2...5).focused($focused)
                .fixedSize(horizontal: false, vertical: true).padding(4)
            if model.sessionID == nil {
                Text("Open a project to attach a note.").foregroundStyle(FlightDeck.warning)
            } else if let proposal, model.projectedBytes(for: proposal) > 4096 {
                Text("Shorten the draft before sending.").foregroundStyle(FlightDeck.warning)
            } else if editor.editingText {
                Text("This page can read preview text.").foregroundStyle(FlightDeck.muted)
            }
            HStack {
                if saved {
                    Button {
                        model.remove(editor.pin)
                        browser.noteEditor = nil
                    } label: { Image(systemName: "trash") }
                        .buttonStyle(.plain).help("Remove from draft").accessibilityLabel("Remove from draft")
                }
                if let proposal {
                    SaveToolSnapshot(pin: proposal).disabled(editor.editingText && empty)
                }
                Spacer()
                Button("Cancel") { browser.noteEditor = nil }.keyboardShortcut(.cancelAction)
                Button(editor.editingText ? "Preview" : (saved ? "Save" : "Add note")) {
                    guard let proposal, browser.surfaceID == proposal.surfaceID else { return }
                    browser.noteEditor = nil
                    model.stageWebChange(proposal, in: browser)
                }
                .keyboardShortcut(.return, modifiers: .command)
                .buttonStyle(.borderedProminent)
                .disabled(proposal == nil || model.sessionID == nil || editor.value == editor.initial ||
                          (empty && (editor.editingText || !saved)))
            }
        }
        .font(FlightDeck.TypeScale.secondary)
        .disabled(model.busy)
        .task {
            // Let the canvas finish the gesture and release first responder.
            await Task.yield()
            if !Task.isCancelled { focused = true }
        }
    }
}
