import SwiftUI
import RexyClient

// AppKit can leave the window itself focused after a sheet closes. Keep the
// input control, since a shared field editor can move to another text field.
@MainActor
struct SearchFocus {
    private weak var target: NSView?
    private let selection: NSRange

    init?() {
        guard let editor = NSApp.keyWindow?.firstResponder as? NSTextView else { return nil }
        target = editor.isFieldEditor ? editor.delegate as? NSView : editor
        selection = editor.selectedRange()
    }

    func restore() -> Bool {
        guard let target, let window = target.window, !target.isHiddenOrHasHiddenAncestor,
              window.makeFirstResponder(target), let editor = window.firstResponder as? NSTextView else {
            return false
        }
        if NSMaxRange(selection) <= editor.string.utf16.count { editor.setSelectedRange(selection) }
        return true
    }
}

struct SearchSheet: View {
    enum Destination {
        case chat(ConversationResult)
        case project(URL, ProjectMove?)
        case command(DesktopCommand)
        case file(ProjectFileTarget)
    }

    @EnvironmentObject private var model: DesktopModel
    @State var mode: SearchMode
    let archive: Bool
    let open: (Destination) -> Void
    @State private var showingMemory = false
    @State private var commandQuery = ""
    @State private var initialSearch: ProjectSearch?

    var body: some View {
        // Keep the palette's sheet alive while Accessibility is reading its controls.
        // Presenting a second sheet during dismissal can cycle the SwiftUI view graph.
        if showingMemory, let server = model.workspace, let chat = model.activeChat {
            MemoryView(server: server, chat: chat, tab: .saved)
        } else {
            search
        }
    }

    private var initialProject: URL? {
        if case .group(let url) = mode { return url }
        return nil
    }

    private var search: some View {
        Group {
            switch mode {
            case .projects(let move):
                ProjectFinder(move: move) { open(.project($0, move)) }
            case .conversations, .group:
                ConversationSearch(project: initialProject, archive: archive, commands: { text in
                    commandQuery = text
                    mode = .commands
                }) { open(.chat($0)) }
            case .commands:
                CommandPalette(query: commandQuery) { command in
                    switch command {
                    case .search: mode = .conversations
                    case .findProject:
                        guard command.info(model).enabled else { return }
                        model.recordCommand(command)
                        mode = .projects(nil)
                    case .memory:
                        guard command.info(model).enabled else { return }
                        model.recordCommand(command)
                        showingMemory = true
                    case .quickOpen, .findInProject:
                        guard command.info(model).enabled else { return }
                        model.recordCommand(command)
                        mode = command == .quickOpen ? .files : .projectText
                    default: open(.command(command))
                    }
                }
            case .files:
                if model.hasProject, let root = model.root {
                    QuickOpen(root: root, findText: { text in
                        initialSearch = ProjectSearch(text: text)
                        mode = .projectText
                    }) { open(.file($0)) }.id(root)
                }
            case .projectText:
                if model.hasProject, let root = model.root {
                    FindInProject(root: root, initial: initialSearch ?? model.tabs.projectSearch) {
                        open(.file($0))
                    }.id(root)
                }
            }
        }
        .buttonStyle(.plain)
        .frame(width: 664, height: mode == .files || mode == .projectText ? 358 : 490)
        .background(FlightDeck.field)
        .foregroundStyle(FlightDeck.text)
    }
}

enum ListNavigation {
    static let keys: Set<KeyEquivalent> = [.upArrow, .downArrow, "p", "n", .return]

    static func action(_ key: KeyEquivalent, modifiers: EventModifiers) -> KeyEquivalent? {
        let flags = modifiers.intersection([.command, .shift, .control, .option])
        if flags == .control {
            if key == "p" { return .upArrow }
            if key == "n" { return .downArrow }
        }
        guard flags.isEmpty, key == .upArrow || key == .downArrow || key == .return else { return nil }
        return key
    }
}

struct SearchField: View {
    @Environment(\.dismiss) private var dismiss
    let prompt: String
    let icon: String
    @Binding var query: String
    let focused: FocusState<Bool>.Binding
    let navigate: (KeyEquivalent) -> Void

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: icon).foregroundStyle(FlightDeck.muted).accessibilityHidden(true)
            TextField(prompt, text: $query, prompt: Text(""))
                .textFieldStyle(.plain)
                .accessibilityLabel(prompt)
                .overlay(alignment: .leading) {
                    if query.isEmpty {
                        Text(prompt).foregroundStyle(FlightDeck.muted)
                            .allowsHitTesting(false).accessibilityHidden(true)
                    }
                }
                .focused(focused)
                .task {
                    // Let the outgoing field resign before requesting focus in the new mode.
                    await Task.yield()
                    if !Task.isCancelled { focused.wrappedValue = true }
                }
                .onKeyPress(keys: ListNavigation.keys) { key in
                    guard let action = ListNavigation.action(key.key, modifiers: key.modifiers),
                          let editor = NSApp.keyWindow?.firstResponder as? NSTextView,
                          !editor.hasMarkedText() else { return .ignored }
                    navigate(action)
                    return .handled
                }
            if !query.isEmpty {
                Button { query = ""; focused.wrappedValue = true } label: { Image(systemName: "xmark.circle.fill") }
                    .iconControl("Clear search")
                    .foregroundStyle(FlightDeck.muted)
            }
            Button { dismiss() } label: {
                Image(systemName: "xmark")
            }
            .keyboardShortcut(.cancelAction)
            .iconControl("Close search")
            .foregroundStyle(FlightDeck.muted)
        }
        .font(FlightDeck.TypeScale.title)
        .padding(.horizontal, 18).frame(height: 54)
    }
}

struct SearchFooter<Status: View>: View {
    let action: String
    let hasResults: Bool
    @ViewBuilder let status: () -> Status

    var body: some View {
        HStack(spacing: 10) {
            status()
            Spacer()
            if hasResults {
                Label("Navigate", systemImage: "arrow.up.arrow.down")
                Label(action, systemImage: "return")
            }
        }
        .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
        .padding(.horizontal, 18).frame(height: 38)
    }
}
