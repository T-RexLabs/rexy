import RexyClient
import Security
import SwiftUI

/// The harness owns browser credentials. Only desktop API keys belong in this Keychain service.
enum ProviderKeys {
    private static func query(_ provider: Provider) -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword,
         kSecAttrService as String: "com.t-rexlabs.rexy.desktop.providers",
         kSecAttrAccount as String: provider.rawValue]
    }

    static func read(_ provider: Provider) throws -> String {
        var request = query(provider)
        request[kSecReturnData as String] = true
        var item: CFTypeRef?
        let status = SecItemCopyMatching(request as CFDictionary, &item)
        guard status == errSecSuccess, let data = item as? Data,
              let value = String(data: data, encoding: .utf8) else {
            throw ClientError("Couldn’t read this key. Unlock Keychain or enter a new API key.")
        }
        return value
    }

    static func save(_ value: String, for provider: Provider) throws {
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

    static func remove(_ provider: Provider) throws {
        let result = SecItemDelete(query(provider) as CFDictionary)
        guard result == errSecSuccess || result == errSecItemNotFound else {
            throw ClientError("Couldn’t remove the key. Unlock Keychain and try again.")
        }
    }
}

struct ProviderSetup: View {
    @EnvironmentObject private var model: DesktopModel
    @Environment(\.dismiss) private var dismiss
    @State private var provider = Provider.chatgpt
    @State private var key = ""
    @State private var models: [ProviderModel] = []
    @State private var selected = ""
    @State private var issue: String?
    @State private var status = ""
    @State private var operation: Task<Void, Never>?
    @State private var saving = false
    @State private var forgetting = false
    @State private var saved = false
    @State private var useSaved = false
    @State private var verified: ProviderProfile?

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                RexyAvatar()
                Text("Connect a provider").font(.title2.bold())
            }
            Picker("Provider", selection: $provider) {
                ForEach(Provider.allCases, id: \.self) { choice in
                    Text(choice.name).tag(choice)
                }
            }
            .labelsHidden().pickerStyle(.segmented)
            .disabled(operation != nil)
            .onChange(of: provider, initial: true) { reset() }
            VStack(alignment: .leading, spacing: 12) {
                if provider == .chatgpt {
                    Text("Use your ChatGPT subscription").font(.headline)
                    Text("Continue in your browser or reuse Rexy’s default ChatGPT sign-in. Your account determines which models are available.")
                        .foregroundStyle(FlightDeck.muted)
                    HStack {
                        Button("Sign in with ChatGPT") { discover(login: true) }
                        Button("Use existing sign-in") { discover(login: false) }
                    }
                } else {
                    Text("\(provider.name) API key").font(.headline)
                    if saved {
                        HStack {
                            Toggle("Use saved key", isOn: $useSaved)
                                .onChange(of: useSaved) { invalidate(); key = "" }
                            Spacer()
                            Button("Forget key…") { forgetting = true }
                        }
                    }
                    if !useSaved {
                        SecureField("Paste API key", text: $key)
                            .onChange(of: key) { invalidate() }
                            .onSubmit { discover(login: false) }
                    }
                    Text("API usage is billed separately. Rexy checks the key with \(provider.name) and saves it to this Mac’s Keychain when you continue.")
                        .foregroundStyle(FlightDeck.muted)
                    Button("Load models") { discover(login: false) }
                        .disabled(!useSaved && key.isEmpty)
                }
                if !models.isEmpty {
                    Divider()
                    Picker("Model", selection: $selected) {
                        ForEach(models) { entry in
                            Text(entry.label == entry.id ? entry.id : "\(entry.label) · \(entry.id)").tag(entry.id)
                        }
                    }
                }
            }
            .disabled(operation != nil)
            .padding(16).frame(maxWidth: .infinity, alignment: .leading)
            .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
            if operation != nil {
                HStack { ProgressView().controlSize(.small); Text(status) }
            } else if let issue {
                Text(issue).foregroundStyle(FlightDeck.warning)
            }
            Text("Messages and project context may be sent to \(provider.name). Desktop keeps separate history for each provider.")
                .font(.callout).foregroundStyle(FlightDeck.muted)
            HStack {
                Button(operation == nil ? "Cancel" : "Stop") {
                    if let operation { operation.cancel() } else { dismiss() }
                }
                .keyboardShortcut(.cancelAction).disabled(saving)
                Spacer()
                Button(model.providerTarget == nil ? "Save & Choose Folder…" : "Save & Open Project") {
                    save()
                }
                .keyboardShortcut(.defaultAction)
                .disabled(operation != nil || verified == nil || selected.isEmpty)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(24).frame(width: 472)
        .background(FlightDeck.panel)
        .foregroundStyle(FlightDeck.text)
        .interactiveDismissDisabled(operation != nil)
        .onDisappear { operation?.cancel(); key = ""; verified = nil }
        .confirmationDialog("Forget this \(provider.name) API key?", isPresented: $forgetting) {
            Button("Forget Key", role: .destructive) {
                perform("Removing key…", saving: true) {
                    let choice = provider
                    try await Task.detached { try ProviderKeys.remove(choice) }.value
                    UserDefaults.standard.removeObject(forKey: preference)
                    reset()
                }
            }
        } message: { Text("This removes the saved key from Keychain. An open workspace will keep its connection until closed.") }
    }

    private var preference: String { "desktop.model." + provider.rawValue }

    private func invalidate() {
        issue = nil
        verified = nil
        models = []
        selected = ""
    }

    private func reset() {
        invalidate()
        key = ""
        saved = provider != .chatgpt && UserDefaults.standard.string(forKey: preference) != nil
        useSaved = saved
    }

    private func perform(_ message: String, saving: Bool = false,
                         action: @escaping @MainActor () async throws -> Void) {
        guard operation == nil else { return }
        self.saving = saving
        issue = nil
        status = message
        operation = Task { @MainActor in
            defer { self.saving = false; operation = nil }
            do { try await action() }
            catch { if !Task.isCancelled { issue = error.localizedDescription } }
        }
    }

    private func discover(login: Bool) {
        guard operation == nil else { return }
        invalidate()
        perform(login ? "Finish signing in in your browser…" : "Checking available models…") {
            let binary = try model.serverURL()
            let choice = provider
            var secret = key
            if useSaved { secret = try await Task.detached { try ProviderKeys.read(choice) }.value }
            let config = try DesktopModel.support().appendingPathComponent("Providers/" + choice.rawValue)
            let profile = try ProviderProfile(provider: choice, config: config, apiKey: secret)
            try Task.checkCancellation()
            if login { try await profile.login(binary: binary) }
            status = "Checking available models…"
            let list = try await profile.models(binary: binary)
            try Task.checkCancellation()
            let previous = UserDefaults.standard.string(forKey: preference)
            selected = list.first { $0.id == previous }?.id ?? list.first?.id ?? ""
            models = list
            verified = profile
        }
    }

    private func save() {
        guard let verified, models.contains(where: { $0.id == selected }) else { return }
        perform("Saving provider…", saving: true) {
            try await verified.configure(binary: model.serverURL(), model: selected)
            if provider != .chatgpt && !useSaved {
                let value = key.trimmingCharacters(in: .whitespacesAndNewlines)
                let choice = provider
                try await Task.detached { try ProviderKeys.save(value, for: choice) }.value
            }
            UserDefaults.standard.set(selected, forKey: preference)
            model.pendingProfile = DesktopModel.Setup(profile: verified, selected: selected, models: models)
            dismiss()
        }
    }
}
