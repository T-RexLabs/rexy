import Foundation
import XCTest
@testable import RexyClient

final class ProviderTests: XCTestCase {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)

    override func setUpWithError() throws {
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws { try FileManager.default.removeItem(at: dir) }

    func testProviderEnvironmentIsScoped() throws {
        let base = ["OPENAI_BASE_URL": "https://example.invalid", "OPENAI_API_PROTOCOL": "override",
                    "ANTHROPIC_API_KEY": "other", "HOME": "/user", "REXY_EMBEDDED_SETUP": "1"]
        let profile = try ProviderProfile(provider: .openai, config: dir, apiKey: "  fixture-key\n")
        XCTAssertEqual(profile.environment(base), ["HOME": "/user", "XDG_CONFIG_HOME": dir.path,
                                                    "OPENAI_API_KEY": "fixture-key"])
        for bad in ["", "  ", "key\nnext", "one two", "key\0"] {
            XCTAssertThrowsError(try ProviderProfile(provider: .anthropic, config: dir, apiKey: bad))
        }
        let chat = try ProviderProfile(provider: .chatgpt, config: dir)
        XCTAssertNil(chat.environment(base)["ANTHROPIC_API_KEY"])
    }

    func testDiscoveryAndSignIn() async throws {
        let binary = dir.appendingPathComponent("stub")
        let stub = #"""
        #!/bin/sh
        case "$*" in
          'login --account default') exit 0 ;;
          'setup-models --provider chatgpt') echo null ;;
          'setup-models --provider openai') echo '[{"id":"test","label":"Test"},{"id":"test","label":"duplicate"}]' ;;
          *) echo "$ANTHROPIC_API_KEY" >&2; exit 1 ;;
        esac
        """#
        try stub.write(to: binary, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: binary.path)
        let chat = try ProviderProfile(provider: .chatgpt, config: dir)
        try await chat.login(binary: binary)
        do {
            _ = try await chat.models(binary: binary)
            XCTFail("Missing sign-in")
        } catch { XCTAssertTrue(error.localizedDescription.contains("Sign in")) }
        let openAI = try ProviderProfile(provider: .openai, config: dir, apiKey: "fixture")
        let models = try await openAI.models(binary: binary)
        XCTAssertEqual(models.map(\.id), ["test"])
        let rejected = try ProviderProfile(provider: .anthropic, config: dir, apiKey: "secret-fixture")
        do {
            _ = try await rejected.models(binary: binary)
            XCTFail("Accepted invalid credentials")
        } catch { XCTAssertFalse(error.localizedDescription.contains("secret-fixture")) }
    }

    func testBundledProviderAndModelSelectionWithoutInference() async throws {
        guard let path = ProcessInfo.processInfo.environment["REXY_TEST_SERVER"] else {
            throw XCTSkip("Set REXY_TEST_SERVER to the matching executable")
        }
        let binary = URL(fileURLWithPath: path)
        let root = dir.appendingPathComponent("project")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        for provider in [Provider.openai, .anthropic] {
            let config = dir.appendingPathComponent(provider.rawValue)
            let profile = try ProviderProfile(provider: provider, config: config, apiKey: "secret-fixture")
            try await profile.configure(binary: binary, model: "fixture-model")
            let saved = try String(contentsOf: config.appendingPathComponent("rexy/provider.json"), encoding: .utf8)
            XCTAssertTrue(saved.contains("fixture-model"))
            XCTAssertFalse(saved.contains("secret-fixture"))
            let server = try await Workspace.connect(binary: binary, root: root, state: config.appendingPathComponent("state"),
                                                     offline: false, profile: profile)
            let id = UUID().uuidString
            try await server.open(id)
            let catalog = try await server.catalog(id)
            XCTAssertEqual(catalog.choices.current, "fixture-model")
            let row = try XCTUnwrap(catalog.choices.models.first { $0.id == "fixture-model" })
            let selected = try await server.selectModel(row, in: id)
            XCTAssertEqual(selected.choices.currentConnection, row.connection)
            await server.close()
        }
    }
}
