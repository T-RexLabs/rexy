import RexyClient
import SwiftUI

extension DesktopModel {
    var sendHint: String {
        if options.plan { return "Request a plan once (Return). File access stays the same." }
        guard hasProject else { return "Send message (Return)" }
        switch review.access {
        case .readOnly: return "Send in read-only mode (Return)"
        case .review: return "Send message (Return). Review proposals before files change."
        case .editFiles: return "Send message (Return). Rexy can edit project files directly."
        }
    }
}

struct ComposerOptions: Equatable, Codable {
    var goal = ""
    var plan = false

    private static let legacyPlan = "\n\nOutline a step-by-step plan. Ask about missing requirements before taking action."

    private static let planRequest = legacyPlan + " Do not edit files in this turn."

    static func caption(_ message: String) -> String? {
        let prompt = DesktopAction.userText(message)
        guard let suffix = [planRequest, legacyPlan].first(where: { prompt.hasSuffix($0) }) else { return ReviewRequest.chatCaption(message) }
        let request = String(prompt.dropLast(suffix.count))
        return (ReviewRequest.chatCaption(request) ?? request) + "\n\nPlan requested"
    }

    func applying(to request: String) -> String {
        guard !request.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return request }
        var text = request
        if !goal.isEmpty { text += "\n\nConversation goal: " + goal }
        if plan { text += Self.planRequest }
        return text
    }
}

/// Keep the button compact while the native menu sizes itself to its longest command.
struct ComposerAddMenu: NSViewRepresentable {
    let model: DesktopModel
    @Binding var editingGoal: Bool

    @MainActor final class Commands: NSObject, NSMenuDelegate {
        var owner: ComposerAddMenu
        init(_ owner: ComposerAddMenu) { self.owner = owner }

        func menuNeedsUpdate(_ menu: NSMenu) {
            let planItem = menu.items.first { $0.action == #selector(plan) }
            planItem?.state = owner.model.options.plan ? .on : .off
        }

        @objc func attach() { owner.model.pickAttachments() }
        @objc func library() { owner.model.pickingLibrary = true }
        @objc func collections() { owner.model.runCommand(.collections) }
        @objc func goal() { owner.editingGoal = true }
        @objc func plan() { owner.model.options.plan.toggle() }
    }

    func makeCoordinator() -> Commands { Commands(self) }

    func makeNSView(context: Context) -> NSPopUpButton {
        let button = NSPopUpButton(frame: .zero, pullsDown: true)
        button.isBordered = false
        button.imagePosition = .imageOnly
        button.contentTintColor = NSColor(FlightDeck.muted)
        (button.cell as? NSPopUpButtonCell)?.arrowPosition = .noArrow
        button.setAccessibilityLabel("Add to message")
        button.toolTip = "Add to message"
        button.menu = Self.makeMenu(context.coordinator)
        return button
    }

    static func makeMenu(_ commands: Commands) -> NSMenu {
        let menu = NSMenu()
        menu.delegate = commands
        menu.minimumWidth = 212
        func add(_ title: String, _ symbol: String, _ action: Selector?) {
            let item = menu.addItem(withTitle: title, action: action, keyEquivalent: "")
            item.image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil)
            item.target = commands
        }
        // A pull-down button reserves its first item for the closed state.
        add("", "plus", nil)
        add("Files", "paperclip", #selector(Commands.attach))
        add("Library", "books.vertical", #selector(Commands.library))
        menu.addItem(.separator())
        add("Knowledge bases", "folder.badge.gearshape", #selector(Commands.collections))
        add("Goal", "target", #selector(Commands.goal))
        add("Plan", "list.number", #selector(Commands.plan))
        return menu
    }

    func updateNSView(_ button: NSPopUpButton, context: Context) {
        context.coordinator.owner = self
        button.isEnabled = context.environment.isEnabled
    }
}

struct ComposerChips: View {
    @EnvironmentObject private var model: DesktopModel
    @Binding var editingGoal: Bool

    var body: some View {
        if !model.options.goal.isEmpty || model.options.plan || model.suggestActions {
            HStack(spacing: 6) {
                if !model.options.goal.isEmpty {
                    Button { editingGoal = true } label: {
                        Label {
                            Text(verbatim: model.options.goal).lineLimit(1)
                        } icon: {
                            Image(systemName: "target")
                        }
                    }
                    .help("Edit chat goal · \(model.options.goal)")
                }
                if model.options.plan {
                    Button("Plan once ×") { model.options.plan = false }
                        .help("Ask for a plan on this message only. File access stays the same. Click to remove.")
                        .fixedSize()
                }
                if model.suggestActions {
                    Button("Suggest actions ×") { model.suggestActions = false }
                        .help("Stop asking for workspace suggestions")
                        .fixedSize()
                }
            }
            .font(FlightDeck.TypeScale.secondary).buttonStyle(.bordered).tint(FlightDeck.accent)
        }
    }
}

struct ChatGoalEditor: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    @State var goal: String
    private var trimmed: String { goal.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Label("Chat goal", systemImage: "target").font(FlightDeck.TypeScale.heading)
            Text("Rexy includes this goal with each message you send in this chat. It does not run in the background.")
                .foregroundStyle(FlightDeck.muted)
            TextField("What do you want to achieve?", text: $goal, axis: .vertical)
                .lineLimit(2...5).textFieldStyle(.roundedBorder)
            HStack {
                if !model.options.goal.isEmpty {
                    Button("Clear Goal") { model.setGoal(""); dismiss() }
                }
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Save Goal") { model.setGoal(trimmed); dismiss() }
                    .keyboardShortcut(.defaultAction)
                    .disabled(trimmed.isEmpty || trimmed.utf8.count > 512)
            }
            if trimmed.utf8.count > 512 { Text("Shorten the goal to 512 bytes.").foregroundStyle(FlightDeck.warning) }
        }
        .padding(22).frame(width: 410).background(FlightDeck.panel)
    }
}
