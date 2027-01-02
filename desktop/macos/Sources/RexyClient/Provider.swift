import Foundation

public enum Provider: String, Sendable, CaseIterable {
    case chatgpt, openai, anthropic

    public var name: String {
        switch self {
        case .chatgpt: "ChatGPT"
        case .openai: "OpenAI"
        case .anthropic: "Anthropic"
        }
    }
}

public struct ProviderModel: Decodable, Identifiable, Sendable {
    public let id: String
    public let label: String
}

public struct ProviderProfile: Sendable {
    public let provider: Provider
    public let connection: String
    private let config: URL
    private let key: String

    public init(provider: Provider, config: URL, apiKey: String = "", name: String = "") throws {
        connection = try Self.connectionName(provider, name: name)
        self.provider = provider
        self.config = config
        key = apiKey.trimmingCharacters(in: .whitespacesAndNewlines)
        if provider != .chatgpt {
            guard !key.isEmpty, key.utf8.count <= 4096,
                  key.utf8.allSatisfy({ (33...126).contains($0) }) else {
                throw ClientError("Enter a single API key without spaces or line breaks.")
            }
        }
    }

    public static func connectionName(_ provider: Provider, name: String) throws -> String {
        if name.isEmpty { return provider.rawValue }
        guard provider != .chatgpt, name.range(of: "^[a-zA-Z0-9_-]{1,40}\\z", options: .regularExpression) != nil else {
            throw ClientError("Use up to 40 letters, numbers, dashes or underscores for the connection name.")
        }
        return provider.rawValue + "-" + name.lowercased()
    }

    public static func parseSlot(_ slot: String) throws -> (provider: Provider, name: String) {
        let parts = slot.split(separator: "-", maxSplits: 1)
        let name = parts.count == 2 ? String(parts[1]) : ""
        guard let raw = parts.first, let provider = Provider(rawValue: String(raw)),
              try connectionName(provider, name: name) == slot else {
            throw ClientError("Check the saved connection name.")
        }
        return (provider, name)
    }

    public func account(binary: URL) async throws -> String? {
        guard provider == .chatgpt else { return nil }
        let data = try await run(binary, ["accounts"], timeout: 10, failure: "Rexy couldn’t read the account vault.")
        for line in String(decoding: data, as: UTF8.self).components(separatedBy: "\n") {
            let fields = line.components(separatedBy: "\t")
            if fields.count == 3, fields[0] == "default", fields[2] == "signed in" {
                return fields[1].isEmpty ? "Default account" : fields[1]
            }
        }
        return nil
    }

    public func signOut(binary: URL) async throws {
        guard provider == .chatgpt else { throw ClientError("API keys are managed in Keychain.") }
        _ = try await run(binary, ["logout", "--account", "default"], timeout: 40,
                          failure: "Couldn’t sign out. Check Rexy’s account vault.")
    }

    // Only the explicit “Use Rexy configuration” path inherits custom endpoints and credentials.
    func environment(_ base: [String: String]) -> [String: String] {
        var env = base.filter { name, _ in
            !name.hasPrefix("OPENAI_") && !name.hasPrefix("ANTHROPIC_") && !name.hasPrefix("REXY_")
        }
        env["XDG_CONFIG_HOME"] = config.path
        if provider != .chatgpt { env[provider.rawValue.uppercased() + "_API_KEY"] = key }
        return env
    }

    private func run(_ binary: URL, _ args: [String], timeout: TimeInterval, failure: String) async throws -> Data {
        try await Helper.run(binary, arguments: args, environment: environment(ProcessInfo.processInfo.environment),
                             timeout: timeout, failure: failure)
    }

    public func login(binary: URL) async throws {
        guard provider == .chatgpt else { throw ClientError("Only ChatGPT uses browser sign-in.") }
        _ = try await run(binary, ["login", "--account", "default"], timeout: 330,
                          failure: "Sign-in didn’t finish. Retry in your browser with the same account as Rexy’s default sign-in.")
    }

    /// Rotate the shared grant in the server. No token crosses the helper boundary.
    public func renew(binary: URL) async throws {
        guard provider == .chatgpt else { throw ClientError("Only ChatGPT uses sign-in renewal.") }
        _ = try await run(binary, ["renew", "--account", "default"], timeout: 30,
                          failure: "Couldn’t renew ChatGPT access. Check your connection or sign in again.")
    }

    public func models(binary: URL) async throws -> [ProviderModel] {
        let failure = provider == .chatgpt
            ? "Couldn’t load ChatGPT models. Check your connection and sign in again."
            : "Couldn’t load \(provider.name) models. Check the key, model-list access and your connection."
        let data = try await run(binary, ["setup-models", "--provider", provider.rawValue],
                                 timeout: 75, failure: failure)
        let result = try JSONDecoder().decode([ProviderModel]?.self, from: data)
        if result == nil && provider == .chatgpt { throw ClientError("Sign in with ChatGPT first.") }
        var seen = Set<String>()
        let models = (result ?? []).filter { Self.valid($0.id) && seen.insert($0.id).inserted }
        guard !models.isEmpty else { throw ClientError(failure) }
        // The official OpenAI catalog mixes chat and dedicated media endpoints.
        // Keep unknown model families and leave configured gateway catalogs alone.
        guard provider == .openai else { return models }
        let media = ["gpt-image", "chatgpt-image", "gpt-realtime", "gpt-audio", "gpt-live",
                     "gpt-4o-realtime", "gpt-4o-audio", "gpt-4o-mini-audio", "gpt-4o-mini-realtime", "sora"]
        let chat = models.filter { model in
            !media.contains { model.id == $0 || model.id.hasPrefix($0 + "-") }
        }
        guard !chat.isEmpty else { throw ClientError("Connected to OpenAI, but no chat models are available for this key.") }
        return chat
    }

    private static func valid(_ model: String) -> Bool {
        !model.isEmpty && model.utf8.count <= 256 && !model.hasPrefix("-")
            && model.rangeOfCharacter(from: .whitespacesAndNewlines.union(.controlCharacters)) == nil
    }

    public func configure(binary: URL, model: String) async throws {
        guard Self.valid(model) else { throw ClientError("Choose a valid model ID.") }
        _ = try await run(binary, ["configure", "--provider", provider.rawValue, "--model", model],
                          timeout: 30, failure: "Couldn’t save this model. Reconnect and try again.")
    }
}

public struct ModelCatalog: Decodable, Sendable {
    public struct Entry: Decodable, Hashable, Sendable {
        public let id, label, connection, provider: String
        public let reasoningEfforts: [String]?
    }
    public struct Choices: Decodable, Sendable {
        public let current, currentConnection: String
        public let currentEffort: String?
        public let models: [Entry]
        public let selectable: Bool
        public let notice: String?
    }
    public func entries(for models: [ProviderModel]) -> [Entry] {
        guard let current = choices.models.first(where: { $0.connection == choices.currentConnection }) else {
            return []
        }
        return models.map { model in
            let row = choices.models.first { $0.id == model.id && $0.connection == current.connection }
            return Entry(id: model.id, label: model.label, connection: current.connection,
                         provider: current.provider, reasoningEfforts: row?.reasoningEfforts)
        }
    }

    public let choices: Choices
    public let pending: Bool
}
