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
    private let config: URL
    private let key: String

    public init(provider: Provider, config: URL, apiKey: String = "") throws {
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
        return models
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
    }
    public struct Choices: Decodable, Sendable {
        public let current, currentConnection: String
        public let models: [Entry]
        public let selectable: Bool
        public let notice: String?
    }
    public func entries(for models: [ProviderModel]) -> [Entry] {
        guard let current = choices.models.first(where: { $0.connection == choices.currentConnection }) else {
            return []
        }
        return models.map { Entry(id: $0.id, label: $0.label, connection: current.connection, provider: current.provider) }
    }

    public let choices: Choices
    public let pending: Bool
}
