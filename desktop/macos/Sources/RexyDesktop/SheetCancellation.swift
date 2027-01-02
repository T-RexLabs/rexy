import AppKit

/// Treat a click on the dimmed parent as the front sheet's Cancel shortcut.
/// Keep the original dismissal callbacks and never click through to the parent.
@MainActor
enum SheetCancellation {
    static func handle(_ event: NSEvent) -> NSEvent? {
        guard let owner = event.window, var sheet = owner.attachedSheet else { return event }
        while let child = sheet.attachedSheet { sheet = child }
        guard !(sheet is NSSavePanel),
              !sheet.frame.contains(owner.convertPoint(toScreen: event.locationInWindow)),
              let cancel = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [],
                                            timestamp: event.timestamp, windowNumber: sheet.windowNumber,
                                            context: nil, characters: "\u{1b}", charactersIgnoringModifiers: "\u{1b}",
                                            isARepeat: false, keyCode: 53) else { return event }
        _ = sheet.performKeyEquivalent(with: cancel)
        return nil
    }
}
