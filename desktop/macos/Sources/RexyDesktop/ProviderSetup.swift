import RexyClient
import SwiftUI

enum DesktopAccount {
    static func requireSame(_ observed: String?, as expected: String?, firstSignIn: Bool = false) throws {
        guard let observed, !observed.isEmpty, observed == expected || (firstSignIn && expected == nil) else {
            throw ClientError("The ChatGPT sign-in changed or expired. Confirm your account before continuing.")
        }
    }
}

struct ProviderSetup: View {
    var managing = false
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    @State private var provider = Provider.chatgpt
    @State private var key = ""
    @State private var account: String?
    @State private var checkingAccount = true
    @State private var accountUnavailable = false
    @State private var accountCheck = 0
    @State private var signOut = false
    @State private var name = ""
    @State private var names: [String] = []
    private var connection: String { (try? ProviderProfile.connectionName(provider, name: name)) ?? "invalid" }
    private var namesKey: String { "connections." + provider.rawValue }
    @State private var models: [ProviderModel] = []
    @State private var selected = ""
    @State private var issue: String?
    @State private var status = ""
    @State private var operation: Task<Void, Never>?
    @State private var saving = false
    @State private var useAsDefault = true
    @State private var forgetting = false
    @State private var saved = false
    @State private var useSaved = false
    @State private var reconnectChoice: Bool?
    @State private var verifiedItem: String?
    private var rememberAccess: Bool {
        reconnectChoice ?? ProviderKeys.canRestore(connection, defaults: model.historyDefaults)
    }
    @State private var advanced = false
    @State private var verified: ProviderProfile?
    @State private var verifiedAccount: String?
    @State private var renewed = false

    private var primaryAction: String {
        if managing { return "Save Connection" }
        guard let current = model.targetSlot else { return "Save and Continue" }
        return connection == current ? "Reconnect" : "Switch Provider"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: FlightDeck.Spacing.panel) {
            HStack {
                RexyAvatar()
                Text(managing ? "Manage connections" : model.targetSlot == nil ? "Connect a provider" : "Provider for this chat").font(FlightDeck.TypeScale.title)
            }
            Picker("Provider", selection: $provider) {
                ForEach(Provider.allCases, id: \.self) { choice in
                    Text(choice.name).tag(choice)
                }
            }
            .labelsHidden().pickerStyle(.segmented)
            .disabled(operation != nil || model.reviewTarget != nil)
            .onAppear {
                provider = model.preferredProvider
                useAsDefault = model.historyDefaults.string(forKey: "desktop.defaultConnection") == nil
            }
            .onChange(of: provider, initial: true) {
                names = model.historyDefaults.stringArray(forKey: namesKey) ?? []
                name = model.connectionName(for: provider)
                advanced = !name.isEmpty
                reset()
            }
            if let target = model.reviewTarget {
                Text("Connect to \(target.source) to review the pending changes in chat \(target.session.prefix(8)).")
            }
            VStack(alignment: .leading, spacing: FlightDeck.Spacing.row) {
                if provider == .chatgpt {
                    if checkingAccount {
                        ProgressView("Checking ChatGPT sign-in…").controlSize(.small)
                    } else if accountUnavailable {
                        Text("Rexy couldn’t read the account vault. Check access and try again.")
                            .foregroundStyle(FlightDeck.warning)
                        Button("Check again") {
                            checkingAccount = true
                            accountCheck += 1
                        }
                    } else if let account {
                        HStack {
                            Label(account, systemImage: "person.crop.circle.badge.checkmark").lineLimit(1)
                            Spacer()
                            Button("Sign out…") { signOut = true }
                        }
                        HStack {
                            if models.isEmpty {
                                Button("Use existing sign-in") { discover() }
                            }
                            if !renewed {
                                Button("Renew access") { discover(.renew) }
                                    .help("Refresh the sign-in shared by Desktop and the terminal without signing out.")
                            }
                            Button("Sign in again…") { discover(.browser) }
                        }
                    } else {
                        Button("Sign in with ChatGPT") { discover(.browser) }
                        if operation == nil {
                            Text("Continue in your browser with your ChatGPT account.")
                                .foregroundStyle(FlightDeck.muted)
                        }
                    }
                } else {
                    if saved {
                        HStack {
                            Toggle("Use saved key", isOn: $useSaved)
                                .onChange(of: useSaved) { invalidate(); key = "" }
                            Spacer()
                            Button("Forget key…") { forgetting = true }
                        }
                    }
                    if !useSaved {
                        SecureField("Paste API key", text: Binding(get: { key }, set: {
                            invalidate()
                            key = $0
                        }))
                        .onSubmit { discover() }
                    }
                    DisclosureGroup(name.isEmpty ? "Connection options" : "Connection · " + name, isExpanded: $advanced) {
                        VStack(alignment: .leading, spacing: FlightDeck.Spacing.small) {
                            HStack {
                                TextField("Connection name (optional)", text: $name)
                                    .onChange(of: name) {
                                        invalidate()
                                        saved = model.historyDefaults.string(forKey: preference) != nil
                                        useSaved = saved
                                        if saved { key = "" }
                                    }
                                if !names.isEmpty || !name.isEmpty {
                                    Menu("Saved") {
                                        Button("Default") { name = "" }
                                        ForEach(names, id: \.self) { savedName in Button(savedName) { name = savedName } }
                                    }.fixedSize()
                                }
                            }.disabled(model.reviewTarget != nil)
                            if !useSaved { Button("Load from .env…") { loadKey() } }
                        }.padding(.top, FlightDeck.Spacing.compact)
                    }
                    .disclosureGroupStyle(SectionDisclosureStyle())
                    if useSaved {
                        Toggle("Reconnect on launch", isOn: Binding(
                            get: { rememberAccess }, set: { reconnectChoice = $0 }
                        ))
                        Text(rememberAccess
                             ? "If Keychain asks, choose Always Allow. A new build may need approval again."
                             : "Rexy will ask you to reconnect next time. Choose Allow for one-time access.")
                            .foregroundStyle(FlightDeck.muted)
                            .fixedSize(horizontal: false, vertical: true)
                    } else {
                        Text("API usage is billed separately. Rexy saves your key in Keychain when you continue.")
                            .foregroundStyle(FlightDeck.muted)
                    }
                    Button(models.isEmpty ? "Test connection" : "Refresh models") { discover() }
                        .disabled(!useSaved && key.isEmpty)
                }
                if !models.isEmpty {
                    Label((renewed ? "Access renewed" : "Connected") + " · \(models.count) models", systemImage: "checkmark.circle")
                        .foregroundStyle(FlightDeck.success)
                    Picker("Default model", selection: $selected) {
                        ForEach(models) { entry in
                            Text(entry.label == entry.id ? entry.id : "\(entry.label) · \(entry.id)").tag(entry.id)
                        }
                    }
                }
            }
            .disabled(operation != nil)
            .task(id: accountCheck) { await updateIdentity() }
            .padding(FlightDeck.Spacing.panel).frame(maxWidth: .infinity, alignment: .leading)
            .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            if operation != nil {
                HStack { ProgressView().controlSize(.small); Text(status) }
            } else if let issue {
                Text(issue).foregroundStyle(FlightDeck.warning)
            }
            if let recovery = model.connectionRecovery, let target = model.providerTarget,
               recovery.slot == connection, issue == nil, verified == nil, operation == nil {
                let reason = provider != .chatgpt && !useSaved
                    ? "Load or enter a key to reconnect." : recovery.reason
                Text(model.projectLabel(target) + " · " + reason)
                    .foregroundStyle(FlightDeck.warning)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if model.reviewTarget == nil {
                Toggle("Use for new chats and projects", isOn: $useAsDefault)
            }
            Text(managing ? "Saving a connection leaves the current chat on its provider."
                 : "Your next message or retry can share this conversation, attachments, enabled sources and project context with \(provider.name). Connecting sends no messages.")
                .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
            HStack {
                Button(operation == nil ? "Cancel" : "Stop") {
                    if let operation {
                        // A legacy Keychain prompt can outlive cancellation.
                        // Release the sheet now and ignore any late result.
                        operation.cancel()
                        self.operation = nil
                        invalidate()
                    } else { dismiss() }
                }
                .keyboardShortcut(.cancelAction).disabled(saving)
                Spacer()
                Button(primaryAction) {
                    save()
                }
                .keyboardShortcut(.defaultAction)
                .disabled(operation != nil || verified == nil || selected.isEmpty ||
                          (model.reviewTarget != nil && model.reviewTarget?.connection != connection))
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(FlightDeck.Spacing.section).frame(width: 472)
        .background(FlightDeck.panel)
        .foregroundStyle(FlightDeck.text)
        .interactiveDismissDisabled(operation != nil)
        .onDisappear { operation?.cancel(); key = ""; verified = nil }
        .confirmationDialog("Sign out of Rexy’s shared default ChatGPT account?", isPresented: $signOut) {
            Button("Sign out", role: .destructive) {
                perform("Signing out…", saving: true) {
                    let profile = try ProviderProfile(provider: .chatgpt, config: DesktopModel.support())
                    try await profile.signOut(binary: model.serverURL())
                    invalidate()
                    account = nil
                    forgetDefault("chatgpt")
                    issue = "Signed out locally. Check connected apps in ChatGPT to confirm revocation."
                }
            }
        } message: { Text("This also affects the terminal and other sessions using this sign-in.") }
        .confirmationDialog("Forget this \(provider.name) API key?", isPresented: $forgetting) {
            Button("Forget Key", role: .destructive) {
                perform("Removing key…", saving: true) {
                    let slot = connection
                    let defaults = model.historyDefaults
                    try await Task.detached { try ProviderKeys.remove(slot, defaults: defaults) }.value
                    names.removeAll { $0 == name.lowercased() }
                    model.historyDefaults.set(names, forKey: namesKey)
                    model.historyDefaults.removeObject(forKey: preference)
                    forgetDefault(slot)
                    reset()
                }
            }
        } message: { Text("This removes the saved key for \(name.isEmpty ? provider.name : name) from Keychain. An open workspace will keep its connection until closed.") }
    }

    private func forgetDefault(_ slot: String) {
        model.historyDefaults.removeObject(forKey: "desktop.account." + slot)
        if model.historyDefaults.string(forKey: "desktop.defaultConnection") == slot {
            model.historyDefaults.removeObject(forKey: "desktop.defaultConnection")
        }
    }

    private var preference: String { "desktop.model." + connection }

    private func updateIdentity() async {
        guard provider == .chatgpt else { return }
        #if !REXY_SCREENSHOTS
        do {
            let profile = try ProviderProfile(provider: .chatgpt, config: DesktopModel.support())
            let result = try await profile.account(binary: model.serverURL())
            guard !Task.isCancelled else { return }
            account = result
            accountUnavailable = false
        } catch {
            guard !Task.isCancelled else { return }
            account = nil
            accountUnavailable = true
        }
        #endif
        checkingAccount = false
    }

    private func invalidate(keepChoice: Bool = false) {
        issue = nil
        verified = nil
        verifiedAccount = nil
        renewed = false
        verifiedItem = nil
        if !keepChoice { reconnectChoice = nil }
        models = []
        selected = ""
    }

    private func reset() {
        invalidate()
        checkingAccount = true
        accountCheck += 1
        key = ""
        saved = provider != .chatgpt && model.historyDefaults.string(forKey: preference) != nil
        useSaved = saved
    }

    private func perform(_ message: String, saving: Bool = false,
                         action: @escaping @MainActor () async throws -> Void) {
        guard operation == nil else { return }
        self.saving = saving
        issue = nil
        status = message
        operation = Task { @MainActor in
            defer {
                if !Task.isCancelled { self.saving = false; operation = nil }
            }
            do {
                try Task.checkCancellation()
                try await action()
            }
            catch { if !Task.isCancelled { issue = error.localizedDescription } }
        }
    }

    private func loadKey() {
        let panel = NSOpenPanel()
        panel.showsHiddenFiles = true
        panel.resolvesAliases = false
        panel.prompt = "Load Key"
        panel.message = "Choose a .env file. Rexy uses only the \(provider.name) API key. Test the connection to send it to \(provider.name)."
        guard panel.runModal() == .OK, let url = panel.url else { return }
        invalidate()
        do {
            key = try ProviderKeyFile.read(url, for: provider)
        } catch {
            key = ""
            issue = error.localizedDescription
        }
    }

    private enum Discovery { case existing, renew, browser }

    private func discover(_ method: Discovery = .existing) {
        guard operation == nil else { return }
        invalidate(keepChoice: true)
        let progress = switch method {
        case .existing: "Checking available models…"
        case .renew: "Renewing ChatGPT access…"
        case .browser: "You have three minutes to sign in through your browser."
        }
        perform(progress) {
            let binary = try model.serverURL()
            let choice = provider
            var secret = key
            var testedItem: String?
            let slot = try ProviderProfile.connectionName(choice, name: name)
            if useSaved {
                status = "Waiting for Keychain access…"
                let savedKey = try await ProviderKeys.read(slot, interactive: true, defaults: model.historyDefaults)
                secret = savedKey.value
                testedItem = savedKey.item
            }
            let config = try DesktopModel.support().appendingPathComponent("Providers/" + slot)
            let profile = try ProviderProfile(provider: choice, config: config, apiKey: secret, name: name)
            try Task.checkCancellation()
            if method == .browser {
                try await profile.login(binary: binary)
            }
            try Task.checkCancellation()
            if choice == .chatgpt {
                let expected = account
                let current = try await profile.account(binary: binary)
                try Task.checkCancellation()
                account = current
                try DesktopAccount.requireSame(current, as: expected, firstSignIn: method == .browser)
                if method == .renew {
                    // A provider can invalidate the previous refresh token
                    // before the helper finishes saving its replacement.
                    saving = true
                    defer { saving = false }
                    try await profile.renew(binary: binary)
                    try Task.checkCancellation()
                    renewed = true
                }
            }
            status = "Checking available models…"
            let list = try await profile.models(binary: binary)
            try Task.checkCancellation()
            let previous = model.historyDefaults.string(forKey: preference)
            selected = list.first { $0.id == previous }?.id ?? list.first?.id ?? ""
            models = list
            verifiedItem = testedItem
            verifiedAccount = choice == .chatgpt ? account : nil
            verified = profile
        }
    }

    private func save() {
        guard let verified, verified.connection == connection, models.contains(where: { $0.id == selected }) else { return }
        perform("Saving provider…", saving: true) {
            let binary = try model.serverURL()
            if verified.provider == .chatgpt {
                let current = try await verified.account(binary: binary)
                do { try DesktopAccount.requireSame(current, as: verifiedAccount) }
                catch {
                    account = current
                    invalidate()
                    throw error
                }
            }
            try await verified.configure(binary: binary, model: selected)
            if useSaved, try ProviderKeys.item(verified.connection, defaults: model.historyDefaults) != verifiedItem {
                invalidate()
                throw ClientError("The saved key changed. Test the connection again.")
            }
            if provider != .chatgpt && !useSaved {
                let value = key.trimmingCharacters(in: .whitespacesAndNewlines)
                let slot = verified.connection
                let defaults = model.historyDefaults
                try await Task.detached { try ProviderKeys.save(value, for: slot, defaults: defaults) }.value
                if !name.isEmpty && !names.contains(name.lowercased()) {
                    names.append(name.lowercased())
                    model.historyDefaults.set(names, forKey: namesKey)
                }
            }
            if useAsDefault && model.reviewTarget == nil {
                model.historyDefaults.set(verified.connection, forKey: "desktop.defaultConnection")
            }
            if provider == .chatgpt {
                model.historyDefaults.set(verifiedAccount, forKey: "desktop.account." + verified.connection)
            } else if !useSaved || rememberAccess {
                ProviderKeys.confirm(verified.connection, defaults: model.historyDefaults)
            } else {
                ProviderKeys.disableRestore(verified.connection, defaults: model.historyDefaults)
            }
            UserDefaults.standard.set(provider.rawValue, forKey: "lastProvider")
            model.historyDefaults.set(selected, forKey: preference)
            if !managing {
                model.pendingProfile = DesktopModel.Setup(profile: verified, selected: selected, models: models)
            }
            dismiss()
        }
    }
}
