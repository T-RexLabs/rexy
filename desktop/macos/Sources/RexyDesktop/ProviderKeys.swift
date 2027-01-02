import Foundation
import LocalAuthentication
import RexyClient
import Security

/// The harness owns browser credentials. Only desktop API keys belong in this Keychain service.
enum ProviderKeys {
    private static func query(_ provider: String) -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword,
         kSecAttrService as String: "com.t-rexlabs.rexy.desktop.providers",
         kSecAttrAccount as String: provider]
    }

    // A rebuilt ad hoc app has a new Keychain identity. The legacy login
    // Keychain may prompt even when LAContext disallows interaction.
    private static let signingIdentity: Data? = {
        var code: SecCode?
        var executable: SecStaticCode?
        var info: CFDictionary?
        guard SecCodeCopySelf([], &code) == errSecSuccess, let code,
              SecCodeCopyStaticCode(code, [], &executable) == errSecSuccess, let executable,
              SecCodeCopySigningInformation(executable, [], &info) == errSecSuccess,
              let values = info as? [String: Any],
              let flags = values[kSecCodeInfoFlags as String] as? UInt32 else { return nil }
        // Ad hoc builds retain their exact code hash. Signed updates can
        // share a marker only within the same team and bundle identifier.
        if !SecCodeSignatureFlags(rawValue: flags).contains(.adhoc),
           let team = values[kSecCodeInfoTeamIdentifier as String] as? String, !team.isEmpty,
           let bundle = Bundle.main.bundleIdentifier {
            return Data("team:\(team):\(bundle)".utf8)
        }
        return values[kSecCodeInfoUnique as String] as? Data
    }()

    static func checkRestore(build: Data?, saved: Data?) throws {
        guard let build, !build.isEmpty, saved == build else {
            throw ClientError("This build needs access to the saved key. Choose Test connection to continue.")
        }
    }

    private static func buildKey(_ slot: String) -> String { "desktop.keyBuild." + slot }

    static func canRestore(_ slot: String, defaults: UserDefaults) -> Bool {
        (try? checkRestore(build: signingIdentity, saved: defaults.data(forKey: buildKey(slot)))) != nil
    }

    private static func itemKey(_ slot: String) -> String { "desktop.keyItem." + slot }

    static func item(_ slot: String, defaults: UserDefaults) throws -> String {
        // Keys saved before replacement used the connection name directly.
        guard let pointer = defaults.object(forKey: itemKey(slot)) else { return slot }
        guard let raw = pointer as? String, let generation = UUID(uuidString: raw) else {
            throw ClientError("The saved key reference is damaged. Create a new named connection.")
        }
        return slot + "#" + generation.uuidString
    }

    static func read(_ slot: String, interactive: Bool, defaults: UserDefaults) async throws -> String {
        let provider = try item(slot, defaults: defaults)
        let context = LAContext()
        if !interactive {
            try checkRestore(build: signingIdentity, saved: defaults.data(forKey: buildKey(slot)))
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
            if context.interactionNotAllowed {
                throw ClientError("Choose Test connection to allow access to the saved key in Keychain.")
            }
            throw ClientError("Keychain didn’t allow access. Unlock it and retry, or turn off Use saved key to enter a key.")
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

    static func save(_ value: String, for slot: String, defaults: UserDefaults) throws {
        try replace(slot, defaults: defaults, add: { account in
            var request = query(account)
            request[kSecValueData as String] = Data(value.utf8)
            request[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
            request[kSecAttrLabel as String] = "Rexy Desktop · " + slot
            guard SecItemAdd(request as CFDictionary, nil) == errSecSuccess else {
                throw ClientError("Unlock Keychain and try saving the key again.")
            }
        }, delete: deleteItem)
    }

    // SecItemUpdate retains the previous caller's access rules. Only a key
    // supplied and tested by the user may become a new item for this build.
    static func replace(_ slot: String, defaults: UserDefaults,
                        add: (String) throws -> Void, delete: (String) throws -> Void) throws {
        let pointer = itemKey(slot)
        let previous = defaults.string(forKey: pointer)
        let marker = defaults.data(forKey: buildKey(slot))
        let old = try item(slot, defaults: defaults)
        let generation = UUID().uuidString
        let new = slot + "#" + generation
        try add(new)
        defaults.removeObject(forKey: buildKey(slot))
        defaults.set(generation, forKey: pointer)
        do {
            guard defaults.synchronize() else { throw ClientError("Couldn’t save the Keychain reference.") }
            if previous != nil || defaults.string(forKey: "desktop.model." + slot) != nil {
                try delete(old)
            }
        } catch {
            defaults.set(previous, forKey: pointer)
            defaults.set(marker, forKey: buildKey(slot))
            if defaults.synchronize() { try delete(new) }
            throw error
        }
    }

    static func confirm(_ slot: String, defaults: UserDefaults, build: Data? = signingIdentity) {
        defaults.set(build, forKey: buildKey(slot))
    }

    static func remove(_ slot: String, defaults: UserDefaults) throws {
        try deleteItem(item(slot, defaults: defaults))
        defaults.removeObject(forKey: itemKey(slot))
        defaults.removeObject(forKey: buildKey(slot))
    }

    private static func deleteItem(_ provider: String) throws {
        let result = SecItemDelete(query(provider) as CFDictionary)
        guard result == errSecSuccess || result == errSecItemNotFound else {
            throw ClientError("Couldn’t remove the key. Unlock Keychain and try again.")
        }
    }
}
