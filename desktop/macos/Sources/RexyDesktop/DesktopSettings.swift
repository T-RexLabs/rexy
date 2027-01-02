import ApplicationServices
import RexyClient
import SwiftUI

struct DesktopSettings: View {
    @EnvironmentObject private var model: DesktopModel
    @State private var section = "General"
    @State private var setup = false
    @State private var accessibilityGranted = AXIsProcessTrusted()
    @AppStorage("desktop.inspectControlTitles") private var controlTitles = false
    @AppStorage("desktop.saveTabs") private var restore = true
    @AppStorage("desktop.bodySize") private var bodySize = FlightDeck.TypeScale.Conversation.defaultSize
    @AppStorage("desktop.home") private var homepage = ""
    @AppStorage("desktop.originsEnabled") private var origins = true
    @AppStorage("desktop.showGuides") private var guides = false
    @AppStorage("desktop.showNumbers") private var numbers = true
    @AppStorage("desktop.wrap") private var wrap = true
    private let sections = ["General", "Appearance", "Providers", "Models", "Workspace", "Browser",
                            "Annotations", "Permissions", "Keyboard Shortcuts", "Backups", "Advanced"]

    var body: some View {
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: FlightDeck.Spacing.tight) {
                RexyWordmark().padding(FlightDeck.Spacing.compact)
                ForEach(sections, id: \.self) { name in
                    Button { section = name } label: {
                        Text(name)
                            .padding(.horizontal, FlightDeck.Spacing.small)
                            .frame(maxWidth: .infinity, minHeight: FlightDeck.Control.row, alignment: .leading)
                            .background(name == section ? FlightDeck.active : .clear,
                                        in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
                            .contentShape(Rectangle())
                    }.buttonStyle(ControlStyle())
                    .accessibilityAddTraits(section == name ? .isSelected : [])
                }
                Spacer()
            }.padding(FlightDeck.Spacing.row).frame(width: 184).background(FlightDeck.panel)
            VStack(alignment: .leading, spacing: FlightDeck.Spacing.panel) {
                Text(section).font(FlightDeck.TypeScale.title)
                Hairline()
                ViewThatFits(in: .vertical) {
                    sectionBody.fixedSize(horizontal: false, vertical: true)
                    ScrollView { sectionBody.padding(.trailing, FlightDeck.Spacing.panel) }
                }
                Spacer(minLength: 0)
            }.padding(FlightDeck.Spacing.section).frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(width: 668, height: 504)
        .background(FlightDeck.field).foregroundStyle(FlightDeck.text)
        .preferredColorScheme(.dark).tint(FlightDeck.accent)
        .sheet(isPresented: $setup, onDismiss: model.finishSetup) {
            ProviderSetup(managing: true).environmentObject(model)
        }
    }

    private var sectionBody: some View {
        VStack(alignment: .leading, spacing: FlightDeck.Spacing.panel) { content }
            .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func guidance(_ text: String) -> some View {
        Text(text)
            .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
            .fixedSize(horizontal: false, vertical: true)
    }

    private func shortcut(_ action: String, _ keys: String) -> some View {
        HStack {
            Text(action)
            Spacer(minLength: FlightDeck.Spacing.small)
            Text(keys).foregroundStyle(FlightDeck.muted)
        }
        .accessibilityElement(children: .combine)
    }

    private var shortcuts: some View {
        let commands = DesktopCommand.allCases.map { $0.info(model) }.filter { $0.keys != nil }
        return VStack(alignment: .leading, spacing: FlightDeck.Spacing.panel) {
            ForEach(DesktopCommand.Group.allCases, id: \.self) { group in
                let rows = commands.filter { $0.group == group }
                if !rows.isEmpty {
                    VStack(alignment: .leading, spacing: FlightDeck.Spacing.small) {
                        Text(group.rawValue).font(FlightDeck.TypeScale.heading)
                        ForEach(rows.indices, id: \.self) { index in
                            shortcut(rows[index].title, rows[index].keys ?? "")
                        }
                        if group == .chat {
                            shortcut("Send message", "Return")
                            shortcut("New line", "Shift Return")
                        }
                    }
                }
            }
            VStack(alignment: .leading, spacing: FlightDeck.Spacing.small) {
                Text("Result lists").font(FlightDeck.TypeScale.heading)
                shortcut("Previous result", "⌃P")
                shortcut("Next result", "⌃N")
            }
            VStack(alignment: .leading, spacing: FlightDeck.Spacing.small) {
                Text("Annotations").font(FlightDeck.TypeScale.heading)
                shortcut("Move, comment, select region", "V, C, R")
                shortcut("Nudge by 1 or 10", "Arrows, Shift Arrows")
                shortcut("Add note, cancel", "Return, Esc")
            }
        }
    }

    @ViewBuilder private var content: some View {
        switch section {
        case "General":
            Toggle("Restore workspace tabs when reopening a chat", isOn: $restore)
            guidance("Web pages wait for you to navigate. Window sharing always requires a fresh selection.")
        case "Appearance":
            HStack {
                Text("Flight Deck")
                Spacer()
                ForEach([FlightDeck.accent, FlightDeck.working, FlightDeck.success,
                         FlightDeck.warning, FlightDeck.error], id: \.self) { color in
                    Circle().fill(color).frame(width: 18, height: 18)
                }
            }
            VStack(alignment: .leading, spacing: FlightDeck.Spacing.small) {
                HStack {
                    Text("Conversation text").accessibilityHidden(true)
                    Spacer()
                    Button("Use Default") { bodySize = FlightDeck.TypeScale.Conversation.defaultSize }
                        .disabled(bodySize == FlightDeck.TypeScale.Conversation.defaultSize)
                        .help("Restore the default conversation size")
                }
                Slider(value: $bodySize, in: FlightDeck.TypeScale.Conversation.range, step: 1)
                    .accessibilityLabel("Conversation text")
            }
            let fonts = FlightDeck.TypeScale.Conversation(size: bodySize)
            Text(AssistantText.render("# Preview · \(Int(bodySize)) pt\nSelect the `h1` heading.", fonts: fonts))
                .font(fonts.body).lineSpacing(fonts.lineSpacing)
        case "Providers":
            let current = model.activeConnection.map(Provider.label) ??
                (model.localDraft ? "Local draft" : model.offline ? "Offline test" : "Rexy configuration")
            LabeledContent("Current chat", value: current)
            Hairline()
            Picker("New chats", selection: Binding(
                get: { model.historyDefaults.string(forKey: "desktop.defaultConnection") ?? "" },
                set: { model.historyDefaults.set($0, forKey: "desktop.defaultConnection"); model.objectWillChange.send() }
            )) {
                if model.historyDefaults.string(forKey: "desktop.defaultConnection") == nil {
                    Text("No default").tag("")
                }
                ForEach(model.savedProviderSlots, id: \.self) { Text(Provider.label($0)).tag($0) }
            }
            .disabled(model.savedProviderSlots.isEmpty)
            Text("Existing conversations keep their provider. Use the model menu in chat to switch.")
                .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
            Button("Manage Connections…") {
                model.providerTarget = model.root
                setup = true
            }.disabled(!model.canSwitchProvider || model.showingProviders)
        case "Models":
            Text("Current conversation")
            ModelMenu()
            guidance("Choose reasoning effort in the model menu when the selected connection advertises it.")
        case "Workspace":
            Toggle("Show file line numbers", isOn: $numbers)
            Toggle("Wrap long lines by default", isOn: $wrap)
            guidance("Drag a divider to resize. Double-click it to restore the default width.")
        case "Browser":
            TextField("New tab address", text: $homepage)
            Toggle("Remember recent site origins", isOn: $origins)
            Button("Clear Recent Sites") { RecentSites.shared.clear() }
        case "Annotations":
            Toggle("Show layout guides on selection", isOn: $guides)
            Toggle("Read titles of buttons, checkboxes and radio buttons", isOn: $controlTitles)
            guidance("Applies to the next frozen window. Titles stay local unless you include one in a note. Secure fields are excluded.")
        case "Permissions":
            Text(accessibilityGranted ? "Accessibility access granted" : "Accessibility access unavailable")
                .onAppear { accessibilityGranted = AXIsProcessTrusted() }
                .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
                    accessibilityGranted = AXIsProcessTrusted()
                }
            Button("Open Accessibility Settings") { Self.openPrivacy("Privacy_Accessibility") }
            Button("Open Screen Recording Settings") { Self.openPrivacy("Privacy_ScreenCapture") }
        case "Backups":
            guidance("Recovery runs before any chat opens. Back up or restore conversations, local Library content, moved chats and drafts together.")
            guidance("Quit Rexy, then reopen it to enter Recovery. You can also hold Option while launching Rexy.")
            Button("Quit for Recovery…") {
                let alert = NSAlert()
                alert.messageText = "Open Recovery on the next launch?"
                alert.informativeText = "Rexy will quit now. Reopen Rexy to create, check or restore a backup."
                alert.addButton(withTitle: "Quit Rexy")
                alert.addButton(withTitle: "Cancel")
                if alert.runModal() == .alertFirstButtonReturn {
                    UserDefaults.standard.set(true, forKey: "desktop.openRecovery")
                    NSApp.terminate(nil)
                    UserDefaults.standard.removeObject(forKey: "desktop.openRecovery")
                }
            }.disabled(model.busy || model.generating || !model.monitors.isEmpty)
            guidance("Backups are private and unencrypted. Keep a separate copy of your project files and external documents. Provider credentials stay on this Mac.")
        case "Keyboard Shortcuts":
            shortcuts
        default:
            #if DEBUG
            TelemetrySettings()
            Hairline()
            #endif
            guidance(DesktopInstallation.current.description).textSelection(.enabled)
            guidance("Private local Rexy server · Protocol 7")
            Button("Show Desktop Data in Finder") {
                if let url = try? DesktopModel.support() { NSWorkspace.shared.activateFileViewerSelecting([url]) }
            }
            Button("Reset text size and browser address") {
                bodySize = FlightDeck.TypeScale.Conversation.defaultSize
                homepage = ""
            }
        }
    }

    static func openPrivacy(_ name: String) {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?" + name) {
            NSWorkspace.shared.open(url)
        }
    }
}
