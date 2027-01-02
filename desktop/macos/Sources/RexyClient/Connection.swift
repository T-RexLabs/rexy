import Foundation

#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// One private stdio connection. Its serial I/O queue owns request order and pipe reads.
/// We poll session.events, so this connection does not receive progress notifications.
final class Connection: @unchecked Sendable {
    private let queue = DispatchQueue(label: "rexy.server.stdio")
    private let child = Process()
    private let exited = DispatchGroup()
    private let input: FileHandle
    private let output: FileHandle
    private var requestID = 0
    private static let limit = 4 * 1024 * 1024

    init(binary: URL, workspace: URL, state: URL, offline: Bool, profile: ProviderProfile? = nil, chatOnly: Bool = false) throws {
        let stdin = Pipe()
        let stdout = Pipe()
        input = stdin.fileHandleForWriting
        output = stdout.fileHandleForReading
        child.standardInput = stdin
        child.standardOutput = stdout
        child.executableURL = binary
        child.arguments = ["--workspace", workspace.path, "--state-dir", state.path]
            + (offline ? ["--offline"] : [])
        var env = ProcessInfo.processInfo.environment
        if let profile {
            guard !offline else { throw ClientError("An offline session cannot use a provider profile.") }
            env = profile.environment(env)
        }
        if !offline { env["REXY_EMBEDDED_SETUP"] = "1" }
        env["REXY_DESKTOP"] = "1"
        #if os(macOS)
        env["REXY_DESKTOP_CONTROL"] = offline ? nil : "1"
        #endif
        env["REXY_CHAT_ONLY"] = chatOnly ? "1" : nil
        child.environment = env
        child.standardError = FileHandle.nullDevice
        // macOS waitUntilExit can remain in the launching thread's run loop when close
        // runs on a different worker. Register before launch so fast exits also signal.
        exited.enter()
        child.terminationHandler = { [exited] _ in exited.leave() }
        do { try child.run() }
        catch {
            child.terminationHandler = nil
            exited.leave()
            throw error
        }
    }

    deinit {
        try? input.close()
        try? output.close()
    }

    func close() async {
        await withCheckedContinuation { done in
            queue.async {
                try? self.input.close()
                if self.exited.wait(timeout: .now() + 3) == .timedOut, self.child.isRunning {
                    self.child.terminate()
                    _ = self.exited.wait(timeout: .now() + 2)
                }
                try? self.output.close()
                done.resume()
            }
        }
    }

    private struct Request<Parameters: Encodable>: Encodable {
        let jsonrpc = "2.0"
        let id: Int
        let method: String
        let params: Parameters
    }

    private struct Reply<Result: Decodable>: Decodable {
        struct Failure: Decodable {
            let message: String
        }

        let jsonrpc: String
        let id: Int
        let result: Result?
        let error: Failure?
    }

    func call<Parameters: Encodable & Sendable, Result: Decodable & Sendable>(
        _ method: String, _ params: Parameters
    ) async throws -> Result {
        try await withCheckedThrowingContinuation { done in
            queue.async {
                do {
                    let result: Result = try self.exchange(method, params)
                    done.resume(returning: result)
                } catch {
                    done.resume(throwing: error)
                }
            }
        }
    }

    private func exchange<Parameters: Encodable, Result: Decodable>(
        _ method: String, _ params: Parameters
    ) throws -> Result {
        guard child.isRunning else {
            throw ClientError("Rexy server exited. Check your provider settings or reopen offline.")
        }

        requestID += 1
        let request = Request(id: requestID, method: method, params: params)
        var bytes = try JSONEncoder().encode(request)
        bytes.append(10)
        try input.write(contentsOf: bytes)

        let data = try readFrame()
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let reply = try decoder.decode(Reply<Result>.self, from: data)
        guard reply.jsonrpc == "2.0", reply.id == requestID else {
            throw ClientError("Unexpected server response. Reopen this workspace.")
        }
        if let error = reply.error {
            throw ClientError(error.message)
        }
        guard let value = reply.result else {
            throw ClientError("Missing server result.")
        }
        return value
    }

    private func readFrame() throws -> Data {
        var frame = Data()
        var descriptor = pollfd(fd: output.fileDescriptor, events: Int16(POLLIN), revents: 0)
        while frame.count < Self.limit {
            let ready = poll(&descriptor, 1, 30_000)
            if ready < 0 && errno == EINTR { continue }
            guard ready > 0 else {
                throw ClientError("Rexy stopped responding. Reopen the project to reconnect.")
            }
            let chunk = output.availableData
            guard !chunk.isEmpty else {
                throw ClientError("Server disconnected. Check the server log or reopen offline.")
            }
            frame.append(chunk)
            if frame.last == 10 && frame.count <= Self.limit {
                return frame
            }
        }
        throw ClientError("Server response exceeded the protocol limit.")
    }
}
