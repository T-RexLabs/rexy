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

extension EnvironmentValues {
    @Entry var searchPresentation: Binding<SearchMode?>? = nil
}

struct SearchSheet: View {
    enum Destination {
        case project(URL, ProjectMove?)
        case command(DesktopCommand)
        case file(ProjectFileTarget)
    }

    @EnvironmentObject private var model: DesktopModel
    @State var mode: SearchMode
    let open: (Destination) -> Void
    @State private var initialSearch: ProjectSearch?

    private var commandQuery: String {
        if case .commandQuery(let query) = mode { return query }
        return ""
    }

    var body: some View {
        Group {
            switch mode {
            case .projects(let move):
                ProjectFinder(move: move) { open(.project($0, move)) }
            case .commands, .commandQuery:
                CommandPalette(query: commandQuery) { command in
                    switch command {
                    case .findProject:
                        guard command.info(model).enabled else { return }
                        model.recordCommand(command)
                        mode = .projects(nil)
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
    @Environment(\.searchPresentation) private var searchPresentation
    let prompt: String
    let icon: String
    @Binding var query: String
    let focused: FocusState<Bool>.Binding
    let navigate: (KeyEquivalent) -> Void
    var showsClose = true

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
                    // Only a transient picker hands off from another search field.
                    if showsClose { await Task.yield() }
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
            if showsClose {
                Button {
                    if let searchPresentation { searchPresentation.wrappedValue = nil } else { dismiss() }
                } label: {
                    Image(systemName: "xmark")
                }
                .keyboardShortcut(.cancelAction)
                .iconControl("Close search")
                .foregroundStyle(FlightDeck.muted)
            }
        }
        .font(showsClose ? FlightDeck.TypeScale.title : FlightDeck.TypeScale.interface)
        .padding(.horizontal, showsClose ? FlightDeck.Spacing.panel : FlightDeck.Spacing.row)
        .frame(height: showsClose ? FlightDeck.Spacing.header : FlightDeck.Spacing.search)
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
