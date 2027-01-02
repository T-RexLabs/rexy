import Foundation
import XCTest
@testable import RexyClient

final class ProviderTests: XCTestCase {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)

    override func setUpWithError() throws {
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws { try FileManager.default.removeItem(at: dir) }

    func testLegacyProviderRoutingAndDeletionStayScopedToHistory() throws {
        let legacy = Data(#"{"connection":"chatgpt","provider":"chatgpt","rows":[],"pinned":[],"hidden":[],"archived":[],"favorite":false,"collapsed":false}"#.utf8)
        var history = try JSONDecoder().decode(ProjectHistory.self, from: legacy)
        XCTAssertEqual(history.providerSlot(for: "one"), "chatgpt")
        history.route("one", to: "openai-team")
        XCTAssertEqual(history.connectionKey, "chatgpt")
        XCTAssertEqual(history.providerSlot(for: "one"), "openai-team")
        XCTAssertEqual(history.providerSlot(for: "two"), "chatgpt")
        history.connection = "anthropic"
        XCTAssertEqual(history.providerSlot(for: "one"), "anthropic")
        history.forget("one", connection: "anthropic")
        history.connection = "chatgpt"
        XCTAssertEqual(history.providerSlot(for: "one"), "openai-team")
        history.forget("one", connection: "chatgpt")
        XCTAssertEqual(history.providerSlot(for: "one"), "chatgpt")
    }

    func testOnlyCanonicalSavedSlotsCanSelectAHistoryDirectory() throws {
        XCTAssertEqual(try ProviderProfile.parseSlot("openai-team-alpha").name, "team-alpha")
        XCTAssertEqual(try ProviderProfile.parseSlot("chatgpt").provider, .chatgpt)
        for slot in ["", ".", "..", "configured", "offline", "openai-", "openai-Team", "chatgpt-team", "openai-../team"] {
            XCTAssertThrowsError(try ProviderProfile.parseSlot(slot), slot)
        }
    }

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
          'accounts') printf 'default\tuser@example.invalid\tsigned in\n' ;;
          'logout --account default') exit 0 ;;
          'login --account default') exit 0 ;;
          'renew --account default') exit 0 ;;
          'setup-models --provider chatgpt') echo null ;;
          'setup-models --provider openai') echo "diagnostic" >&2; echo '[{"id":"gpt-live-1.2","label":"Live"},{"id":"gpt-realtime","label":"Realtime"},{"id":"gpt-image-2","label":"Image"},{"id":"gpt-audio-mini","label":"Audio"},{"id":"test","label":"Test"},{"id":"test","label":"duplicate"}]' ;;
          *) echo "rate limiting $ANTHROPIC_API_KEY" >&2; exit 1 ;;
        esac
        """#
        try stub.write(to: binary, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: binary.path)
        let chat = try ProviderProfile(provider: .chatgpt, config: dir)
        try await chat.login(binary: binary)
        try await chat.renew(binary: binary)
        let account = try await chat.account(binary: binary)
        XCTAssertEqual(account, "user@example.invalid")
        try await chat.signOut(binary: binary)
        XCTAssertThrowsError(try ProviderProfile.connectionName(.openai, name: "../key"))
        XCTAssertEqual(try ProviderProfile.connectionName(.openai, name: "Team"), "openai-team")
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
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("Rate limit"))
            XCTAssertFalse(error.localizedDescription.contains("secret-fixture"))
        }
    }

    func testRenewalAndBrowserFailuresOnlyExposeKnownRemedies() async throws {
        let binary = dir.appendingPathComponent("account-helper")
        let stub = #"""
        #!/bin/sh
        case "$*" in
          'renew --account default') echo "OpenAI declined the authorization request. Sign in again. secret-fixture" >&2 ;;
          'login --account default') echo "ChatGPT returned a different account. secret-fixture" >&2 ;;
        esac
        exit 1
        """#
        try stub.write(to: binary, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: binary.path)
        let chat = try ProviderProfile(provider: .chatgpt, config: dir)
        do {
            try await chat.renew(binary: binary)
            XCTFail("Renewal should have been rejected")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("Sign in again"))
            XCTAssertFalse(error.localizedDescription.contains("secret-fixture"))
        }
        do {
            try await chat.login(binary: binary)
            XCTFail("A different account should have been refused")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("same ChatGPT account"))
            XCTAssertFalse(error.localizedDescription.contains("secret-fixture"))
        }
        let api = try ProviderProfile(provider: .openai, config: dir, apiKey: "test")
        do {
            try await api.renew(binary: binary)
            XCTFail("Key-based accounts cannot use OAuth renewal")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("Only ChatGPT"))
        }
    }

    func testBrowserLaunchFailureIsDistinctFromTimeoutAndDecline() async throws {
        let binary = dir.appendingPathComponent("login-helper")
        let chat = try ProviderProfile(provider: .chatgpt, config: dir)
        for (detail, remedy) in [
            ("Could not open the system browser.", "default browser"),
            ("ChatGPT sign-in callback expired.", "new tab"),
            ("ChatGPT sign-in was declined.", "unchanged")
        ] {
            let stub = "#!/bin/sh\necho '\(detail) secret-fixture' >&2\nexit 1\n"
            try stub.write(to: binary, atomically: true, encoding: .utf8)
            try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: binary.path)
            do {
                try await chat.login(binary: binary)
                XCTFail("Login should fail")
            } catch {
                XCTAssertTrue(error.localizedDescription.contains(remedy))
                XCTAssertFalse(error.localizedDescription.contains("secret-fixture"))
            }
        }
    }

    func testCancellingLoginStopsTheProcess() async throws {
        let binary = dir.appendingPathComponent("cancel-login")
        let marker = dir.appendingPathComponent("running")
        let script = "#!/bin/sh\ntouch \"$XDG_CONFIG_HOME/running\"\nexec sleep 30\n"
        try script.write(to: binary, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: binary.path)
        let profile = try ProviderProfile(provider: .chatgpt, config: dir)
        let task = Task { try await profile.login(binary: binary) }
        for _ in 0..<100 {
            if FileManager.default.fileExists(atPath: marker.path) { break }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTAssertTrue(FileManager.default.fileExists(atPath: marker.path))
        task.cancel()
        do { try await task.value; XCTFail("Cancelled sign-in succeeded") }
        catch is CancellationError {}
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
            let options = catalog.entries(for: [ProviderModel(id: "another-model", label: "Another")])
            let other = try XCTUnwrap(options.first)
            XCTAssertEqual(other.connection, row.connection)
            let switched = try await server.selectModel(other, in: id)
            XCTAssertEqual(switched.choices.current, "another-model")
            XCTAssertEqual(switched.choices.currentConnection, row.connection)
            await server.close()
        }
    }
}
