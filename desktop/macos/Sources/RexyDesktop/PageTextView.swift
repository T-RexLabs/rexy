import SwiftUI

/// The text view owns the selection and native undo stack. The binding holds portable Markdown.
final class PageTextView: NSTextView {
    var focusOnAttach: ((PageTextView) -> Void)?

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        guard window != nil, let focusOnAttach else { return }
        self.focusOnAttach = nil
        DispatchQueue.main.async { [weak self] in
            guard let self, let window = self.window, self.isEditable,
                  !(window.firstResponder is NSTextView && window.firstResponder !== self) else { return }
            focusOnAttach(self)
        }
    }

    var requestLink: ((NSRange) -> Void)?
    var requestBlock: ((NSRange) -> Void)?
    var markdown = true
    var bodyFont = NSFont.systemFont(ofSize: FlightDeck.TypeScale.Conversation.defaultSize)

    func goTo(_ offset: Int) {
        let target = NSRange(location: min(max(0, offset), string.utf16.count), length: 0)
        guard Range(target, in: string) != nil else { return }
        setSelectedRange(target)
        // The text view needs its final width before it can lay out the target line.
        guard target.location < string.utf16.count, let manager = layoutManager,
              let scroll = enclosingScrollView else {
            scrollRangeToVisible(target)
            return
        }
        let glyph = manager.glyphIndexForCharacter(at: target.location)
        let line = manager.lineFragmentRect(forGlyphAt: glyph, effectiveRange: nil)
        let top = line.minY + textContainerOrigin.y
        scroll.contentView.scroll(to: NSPoint(x: 0, y: max(0, top)))
        scroll.reflectScrolledClipView(scroll.contentView)
    }

    func apply(_ edit: PageEdit) {
        window?.makeFirstResponder(self)
        breakUndoCoalescing()
        insertText(edit.text, replacementRange: edit.range)
        setSelectedRange(edit.selection)
        scrollRangeToVisible(edit.selection)
        breakUndoCoalescing()
    }

    func wrap(_ mark: String) {
        apply(.wrap(string as NSString, selectedRange(), with: mark))
    }

    func prefix(_ mark: String) {
        apply(.prefix(string as NSString, selectedRange(), with: mark))
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if markdown, window?.firstResponder === self,
           event.modifierFlags.intersection(.deviceIndependentFlagsMask) == .command {
            switch event.charactersIgnoringModifiers {
            case "b": wrap("**"); return true
            case "i": wrap("*"); return true
            default: break
            }
        }
        return super.performKeyEquivalent(with: event)
    }

    override func insertText(_ value: Any, replacementRange range: NSRange) {
        let input = (value as? NSAttributedString)?.string ?? value as? String
        let selection = selectedRange()
        if markdown, input == "/", let requestBlock, !hasMarkedText(),
           range.location == NSNotFound || range == selection, PageInsert.canStart(in: string, range: selection) {
            super.insertText(value, replacementRange: range)
            requestBlock(NSRange(location: selection.location, length: 1))
            return
        }
        if let requestLink, !hasMarkedText(), selection.length == 0,
           range.location == NSNotFound || range == selection {
            // Consume the shortcut before autosave. The search query never enters the file.
            if input == "[[" {
                requestLink(selection)
                return
            }
            if input == "[", selection.location > 0,
               (string as NSString).character(at: selection.location - 1) == Character("[").utf16.first {
                let first = NSRange(location: selection.location - 1, length: 1)
                super.insertText("", replacementRange: first)
                requestLink(selectedRange())
                return
            }
        }
        super.insertText(value, replacementRange: range)
    }

    // Layout needs real font metrics. Store only plain characters in the draft and on disk.
    func highlight(_ range: NSRange) {
        guard markdown, let storage = textStorage, range.length > 0 else { return }
        storage.beginEditing()
        defer { storage.endEditing() }
        let font = bodyFont
        storage.addAttributes([.font: font, .foregroundColor: NSColor(FlightDeck.text),
                               .paragraphStyle: defaultParagraphStyle ?? NSParagraphStyle.default], range: range)
        let line = (string as NSString).substring(with: range)
        for match in line.matches(of: #/(?m)^#{1,6} [^\n]+|\*\*\*[^*\n]+\*\*\*|\*\*[^*\n]+\*\*|\*[^*\n]+\*|`[^`\n]+`|\[[^\n\[\]]+\]\([^\n)]+\)/#) {
            var span = NSRange(match.range, in: line)
            span.location += range.location
            let token = match.output
            var attributes: [NSAttributedString.Key: Any] = [:]
            if token.hasPrefix("#") {
                attributes[.font] = NSFont.systemFont(ofSize: font.pointSize + 3, weight: .semibold)
            } else if token.hasPrefix("*") {
                var traits: NSFontTraitMask = token.hasPrefix("**") ? .boldFontMask : .italicFontMask
                if token.hasPrefix("***") { traits.insert(.italicFontMask) }
                attributes[.font] = NSFontManager.shared.convert(font, toHaveTrait: traits)
            } else {
                attributes[.foregroundColor] = NSColor(FlightDeck.inlineCode)
                if token.hasPrefix("`") {
                    attributes[.font] = NSFont.monospacedSystemFont(ofSize: font.pointSize - 1, weight: .regular)
                }
            }
            storage.addAttributes(attributes, range: span)
        }
    }
}

struct PageText: NSViewRepresentable {
    @Binding var text: String
    let size: CGFloat
    let markdown: Bool
    let focus: Bool
    let controls: PageWritingControls
    let links: Bool
    var focusLink: String?
    var initialOffset = 0

    final class Coordinator: NSObject, NSTextViewDelegate, NSTextStorageDelegate {
        var value: Binding<String>
        private var changed: NSRange?
        init(_ value: Binding<String>) { self.value = value }

        func textStorage(_ textStorage: NSTextStorage, didProcessEditing mask: NSTextStorageEditActions,
                         range: NSRange, changeInLength delta: Int) {
            if mask.contains(.editedCharacters) { changed = range }
        }

        func textDidChange(_ notification: Notification) {
            guard let view = notification.object as? PageTextView else { return }
            if let changed, NSMaxRange(changed) <= view.string.utf16.count, !view.hasMarkedText() {
                view.highlight((view.string as NSString).lineRange(for: changed))
            }
            changed = nil
            value.wrappedValue = view.string
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator($text) }

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        let view = PageTextView(frame: scroll.contentView.bounds)
        view.isRichText = false
        view.isAutomaticQuoteSubstitutionEnabled = false
        view.isAutomaticDashSubstitutionEnabled = false
        view.isAutomaticTextReplacementEnabled = false
        view.isAutomaticLinkDetectionEnabled = false
        view.allowsUndo = true
        view.drawsBackground = false
        view.textColor = NSColor(FlightDeck.text)
        view.insertionPointColor = NSColor(FlightDeck.accent)
        view.setAccessibilityLabel("Document text")
        view.autoresizingMask = [.width]
        view.isVerticallyResizable = true
        view.isHorizontallyResizable = false
        view.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        view.textContainer?.widthTracksTextView = true
        view.textContainer?.lineFragmentPadding = 0
        let style = NSMutableParagraphStyle()
        style.lineSpacing = (size / 5).rounded()
        view.defaultParagraphStyle = style
        view.markdown = markdown
        view.bodyFont = markdown ? .systemFont(ofSize: size) : .monospacedSystemFont(ofSize: size - 2, weight: .regular)
        view.font = view.bodyFont
        view.string = text
        view.highlight(NSRange(location: 0, length: text.utf16.count))
        view.delegate = context.coordinator
        view.textStorage?.delegate = context.coordinator
        controls.view = view
        if focus {
            view.focusOnAttach = { view in
                view.window?.makeFirstResponder(view)
                if initialOffset > 0 { view.goTo(initialOffset) }
                if let focusLink {
                    for match in view.string.matches(of: #/\]\((?:\.\/)?([a-fA-F0-9-]{36}\.md)(?:#[^)]*)?\)/#)
                        where match.1 == focusLink {
                        let range = NSRange(match.1.startIndex..<match.1.endIndex, in: view.string)
                        view.setSelectedRange(range)
                        view.scrollRangeToVisible(range)
                        break
                    }
                }
            }
        }
        scroll.documentView = view
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        context.coordinator.value = $text
        guard let view = scroll.documentView as? PageTextView else { return }
        view.requestBlock = markdown ? { [weak controls] range in controls?.startBlock(trigger: range) } : nil
        view.requestLink = links ? { [weak controls] range in controls?.startLink(trigger: range) } : nil
    }
}
