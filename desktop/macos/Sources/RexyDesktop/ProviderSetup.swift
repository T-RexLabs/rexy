import LocalAuthentication
import RexyClient
import Security
import SwiftUI

/// The harness owns browser credentials. Only desktop API keys belong in this Keychain service.
enum ProviderKeys {
    private static func query(_ provider: String) -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword,
         kSecAttrService as String: "com.t-rexlabs.rexy.desktop.providers",
         kSecAttrAccount as String: provider]
    }

    // A rebuilt ad hoc app has a new Keychain identity. The legacy login
    // Keychain may prompt even when LAContext disallows interaction.
    private static let developmentBuild: Data? = {
        var code: SecCode?
        var executable: SecStaticCode?
        var info: CFDictionary?
        guard SecCodeCopySelf([], &code) == errSecSuccess, let code,
              SecCodeCopyStaticCode(code, [], &executable) == errSecSuccess, let executable,
              SecCodeCopySigningInformation(executable, [], &info) == errSecSuccess,
              let values = info as? [String: Any],
              let flags = values[kSecCodeInfoFlags as String] as? UInt32,
              SecCodeSignatureFlags(rawValue: flags).contains(.adhoc) else { return nil }
        return values[kSecCodeInfoUnique as String] as? Data
    }()

    static func checkRestore(build: Data?, saved: Data?) throws {
        if let build, saved != build {
            throw ClientError("This build needs access to the saved key. Choose Test connection to continue.")
        }
    }

    private static func buildKey(_ slot: String) -> String { "desktop.keyBuild." + slot }

    static func read(_ provider: String, interactive: Bool) async throws -> String {
        let context = LAContext()
        if !interactive {
            try checkRestore(build: developmentBuild, saved: UserDefaults.standard.data(forKey: buildKey(provider)))
            context.interactionNotAllowed = true
        }
        return try await withTaskCancellationHandler {
            try Task.checkCancellation()
            let key = try await Task.detached {
                try lookup(provider, context: context)
            }.value
            try Task.checkCancellation()
            return key
        } onCancel: {
            context.invalidate()
        }
    }

    private static func lookup(_ provider: String, context: LAContext) throws -> String {
        var request = query(provider)
        request[kSecUseAuthenticationContext as String] = context
        request[kSecReturnData as String] = true
        var item: CFTypeRef?
        let status = SecItemCopyMatching(request as CFDictionary, &item)
        if status == errSecInteractionNotAllowed || status == errSecAuthFailed {
            throw ClientError("Choose Test connection to allow access to the saved key in Keychain.")
        }
        if status == errSecItemNotFound {
            throw ClientError("The saved key is missing. Load or enter a key to reconnect.")
        }
        if status == errSecUserCanceled { throw ClientError("Keychain access cancelled. Your saved connection is unchanged.") }
        guard status == errSecSuccess, let data = item as? Data,
              let value = String(data: data, encoding: .utf8) else {
            throw ClientError("Couldn’t read this key. Unlock Keychain or enter a new API key.")
        }
        // Testing a key must not grant automatic access to this build on relaunch.
        return value
    }

    static func save(_ value: String, for provider: String) throws {
        let request = query(provider)
        let attributes: [String: Any] = [
            kSecValueData as String: Data(value.utf8),
            kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        ]
        var status = SecItemUpdate(request as CFDictionary, attributes as CFDictionary)
        if status == errSecItemNotFound {
            status = SecItemAdd(request.merging(attributes) { _, value in value } as CFDictionary, nil)
        }
        guard status == errSecSuccess else { throw ClientError("Unlock Keychain and try saving the key again.") }
    }

    static func confirm(_ slot: String, defaults: UserDefaults, build: Data? = developmentBuild) {
        defaults.set(build, forKey: buildKey(slot))
    }

    static func remove(_ provider: String) throws {
        let result = SecItemDelete(query(provider) as CFDictionary)
        guard result == errSecSuccess || result == errSecItemNotFound else {
            throw ClientError("Couldn’t remove the key. Unlock Keychain and try again.")
        }
        UserDefaults.standard.removeObject(forKey: buildKey(provider))
    }
}

enum DesktopAccount {
    static func requireSame(_ observed: String?, as expected: String?) throws {
        guard let observed, !observed.isEmpty, observed == expected else {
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
    @State private var advanced = false
    @State private var verified: ProviderProfile?
    @State private var verifiedAccount: String?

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
            .task(id: provider) { await updateIdentity() }
            if let target = model.reviewTarget {
                Text("Connect to \(target.source) to review the pending changes in chat \(target.session.prefix(8)).")
            }
            VStack(alignment: .leading, spacing: FlightDeck.Spacing.row) {
                if provider == .chatgpt {
                    if let account {
                        HStack {
                            Label(account, systemImage: "person.crop.circle.badge.checkmark").lineLimit(1)
                            Spacer()
                            Button("Sign out…") { signOut = true }
                        }
                        if models.isEmpty {
                            HStack {
                                Button("Use existing sign-in") { discover(login: false) }
                                if issue != nil { Button("Sign in again…") { discover(login: true) } }
                            }
                        }
                    } else {
                        Button("Sign in with ChatGPT") { discover(login: true) }
                        Text("Continue in your browser with your ChatGPT account.")
                            .foregroundStyle(FlightDeck.muted)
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
                        .onSubmit { discover(login: false) }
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
                    Text(useSaved ? "Testing reads your key from Keychain. Only \(primaryAction) enables automatic access for this build." :
                         "API usage is billed separately. Rexy saves your key in Keychain when you continue.")
                        .foregroundStyle(FlightDeck.muted)
                    Button(models.isEmpty ? "Test connection" : "Refresh models") { discover(login: false) }
                        .disabled(!useSaved && key.isEmpty)
                }
                if !models.isEmpty {
                    Label("Connected · \(models.count) models", systemImage: "checkmark.circle")
                        .foregroundStyle(FlightDeck.success)
                    Picker("Default model", selection: $selected) {
                        ForEach(models) { entry in
                            Text(entry.label == entry.id ? entry.id : "\(entry.label) · \(entry.id)").tag(entry.id)
                        }
                    }
                }
            }
            .disabled(operation != nil)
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
                    try await Task.detached { try ProviderKeys.remove(slot) }.value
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
        #if !REXY_SCREENSHOTS
        guard provider == .chatgpt else { return }
        guard let profile = try? ProviderProfile(provider: .chatgpt, config: DesktopModel.support()) else { return }
        let result = try? await profile.account(binary: model.serverURL())
        if !Task.isCancelled { account = result }
        #endif
    }

    private func invalidate() {
        issue = nil
        verified = nil
        verifiedAccount = nil
        models = []
        selected = ""
    }

    private func reset() {
        invalidate()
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

    private func discover(login: Bool) {
        guard operation == nil else { return }
        invalidate()
        perform(login ? "Finish signing in in your browser…" : "Checking available models…") {
            let binary = try model.serverURL()
            let choice = provider
            var secret = key
            let slot = try ProviderProfile.connectionName(choice, name: name)
            if useSaved {
                status = "Waiting for Keychain access…"
                secret = try await ProviderKeys.read(slot, interactive: true)
            }
            let config = try DesktopModel.support().appendingPathComponent("Providers/" + slot)
            let profile = try ProviderProfile(provider: choice, config: config, apiKey: secret, name: name)
            try Task.checkCancellation()
            if login {
                try await profile.login(binary: binary)
                try Task.checkCancellation()
                await updateIdentity()
            }
            try Task.checkCancellation()
            let identity = account
            if choice == .chatgpt {
                let current = try await profile.account(binary: binary)
                try Task.checkCancellation()
                account = current
                try DesktopAccount.requireSame(current, as: identity)
            }
            status = "Checking available models…"
            let list = try await profile.models(binary: binary)
            try Task.checkCancellation()
            let previous = model.historyDefaults.string(forKey: preference)
            selected = list.first { $0.id == previous }?.id ?? list.first?.id ?? ""
            models = list
            verifiedAccount = choice == .chatgpt ? identity : nil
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
            if provider != .chatgpt && !useSaved {
                let value = key.trimmingCharacters(in: .whitespacesAndNewlines)
                let slot = verified.connection
                try await Task.detached { try ProviderKeys.save(value, for: slot) }.value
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
            } else {
                ProviderKeys.confirm(verified.connection, defaults: model.historyDefaults)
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
