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
                            "Annotations", "Permissions", "Keyboard Shortcuts", "Advanced"]

    var body: some View {
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 6) {
                RexyWordmark().padding(9)
                ForEach(sections, id: \.self) { name in
                    Button { section = name } label: {
                        Text(name).padding(7).frame(maxWidth: .infinity, alignment: .leading)
                            .background(name == section ? FlightDeck.active : .clear,
                                        in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
                            .contentShape(Rectangle())
                    }.buttonStyle(.plain)
                    .accessibilityAddTraits(section == name ? .isSelected : [])
                }
                Spacer()
            }.padding(12).frame(width: 184).background(FlightDeck.panel)
            VStack(alignment: .leading, spacing: 20) {
                Text(section).font(FlightDeck.TypeScale.title)
                Hairline()
                content
                Spacer()
            }.padding(24).frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(width: 668, height: 504)
        .background(FlightDeck.field).foregroundStyle(FlightDeck.text)
        .preferredColorScheme(.dark).tint(FlightDeck.accent)
        .sheet(isPresented: $setup, onDismiss: model.finishSetup) {
            ProviderSetup().environmentObject(model)
        }
    }

    @ViewBuilder private var content: some View {
        switch section {
        case "General":
            Toggle("Restore workspace tabs when reopening a chat", isOn: $restore)
            Text("Web pages wait for you to navigate. Window sharing always requires a fresh selection.")
        case "Appearance":
            HStack {
                Text("Flight Deck")
                Spacer()
                ForEach([FlightDeck.accent, FlightDeck.working, FlightDeck.success,
                         FlightDeck.warning, FlightDeck.error], id: \.self) { color in
                    Circle().fill(color).frame(width: 18, height: 18)
                }
            }
            VStack(alignment: .leading, spacing: 8) {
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
            Label(model.historyDefaults.string(forKey: "desktop.defaultConnection") ?? "No default connection", systemImage: "network")
            Text("Current chat · " + (model.activeConnection ?? (model.localDraft ? "Local draft" : model.offline ? "Offline test" : "Rexy configuration")))
            Text("Test the connection, change your default model, manage saved keys or sign out of ChatGPT.")
            Button("Manage Connections…") {
                model.providerTarget = model.root
                setup = true
            }.disabled(model.busy || model.showingProviders)
            ForEach(Provider.allCases, id: \.self) { provider in
                if let id = UserDefaults.standard.string(forKey: "desktop.model." + provider.rawValue) {
                    Text("\(provider.name) · \(id)").lineLimit(1)
                }
            }
        case "Models":
            Text("Current conversation")
            ModelMenu().frame(maxWidth: 350)
            Text("Choose reasoning effort in the model menu when the selected connection advertises it.")
        case "Workspace":
            Toggle("Show file line numbers", isOn: $numbers)
            Toggle("Wrap long lines by default", isOn: $wrap)
            Text("Drag a divider to resize. Double-click it to restore the default width.")
        case "Browser":
            TextField("New tab address", text: $homepage)
            Toggle("Remember recent site origins", isOn: $origins)
            Button("Clear Recent Sites") { RecentSites.shared.clear() }
        case "Annotations":
            Toggle("Show layout guides on selection", isOn: $guides)
            Toggle("Read titles of buttons, checkboxes and radio buttons", isOn: $controlTitles)
            Text("Applies to the next frozen window. Titles stay local unless you include one in a note. Secure fields are excluded.")
        case "Permissions":
            Text(accessibilityGranted ? "Accessibility access granted" : "Accessibility access unavailable")
                .onAppear { accessibilityGranted = AXIsProcessTrusted() }
                .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
                    accessibilityGranted = AXIsProcessTrusted()
                }
            Button("Open Accessibility Settings") { Self.openPrivacy("Privacy_Accessibility") }
            Button("Open Screen Recording Settings") { Self.openPrivacy("Privacy_ScreenCapture") }
        case "Keyboard Shortcuts":
            Text("⌘ N   New chat       ⌘ K   Search\n⌘ T   New tab      ⇧ ⌘ T   Reopen tab\n⌘ L   Address\nReturn   Send     Shift Return   New line\nV   Move     C   Comment     R   Region\nArrows   Nudge     Shift + arrows   Nudge by 10\nReturn   Add note      Esc   Cancel").lineSpacing(10)
        default:
            Text("Private local Rexy server · Protocol 7")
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
