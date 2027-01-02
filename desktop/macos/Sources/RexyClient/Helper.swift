import Foundation

/// Run a single bounded helper off the UI thread. Cancellation also closes login's loopback listener.
enum Helper {
    static func run(_ binary: URL, arguments: [String], environment: [String: String],
                    input: Data? = nil, timeout: TimeInterval, failure: String) async throws -> Data {
        let process = Process()
        process.executableURL = binary
        process.arguments = arguments
        process.environment = environment
        process.standardError = FileHandle.nullDevice
        let stdout = Pipe()
        let stdin = Pipe()
        process.standardOutput = stdout
        let diagnostics = ["setup-models", "login", "renew"].contains(arguments.first ?? "") ? Pipe() : nil
        if let diagnostics { process.standardError = diagnostics }
        process.standardInput = stdin
        let task = Task.detached(priority: .userInitiated) {
            guard !Task.isCancelled else { throw CancellationError() }
            let exited = DispatchGroup()
            exited.enter()
            process.terminationHandler = { _ in exited.leave() }
            do { try process.run() }
            catch {
                process.terminationHandler = nil
                exited.leave()
                throw error
            }
            // Keep diagnostics out of the JSON stream. Drain concurrently, retain a bounded prefix,
            // and expose only known error categories to avoid leaking credentials.
            let diagnosticText = Task.detached { () -> String in
                guard let handle = diagnostics?.fileHandleForReading else { return "" }
                defer { try? handle.close() }
                var head = Data()
                while let data = try? handle.read(upToCount: 8192), !data.isEmpty {
                    head.append(data.prefix(16384 - head.count))
                }
                return String(decoding: head, as: UTF8.self)
            }
            let stop = DispatchWorkItem { [weak process] in
                guard let process else { return }
                if process.isRunning { process.terminate() }
            }
            DispatchQueue.global().asyncAfter(deadline: .now() + timeout, execute: stop)
            defer {
                stop.cancel()
                try? stdin.fileHandleForWriting.close()
                try? stdout.fileHandleForReading.close()
                if process.isRunning { process.terminate() }
                _ = exited.wait(timeout: .now() + 2)
            }
            try Task.checkCancellation()
            // The highlighter consumes the entire source before emitting any spans.
            if let input { try stdin.fileHandleForWriting.write(contentsOf: input) }
            try stdin.fileHandleForWriting.close()
            var result = Data()
            while let chunk = try stdout.fileHandleForReading.read(upToCount: 65536), !chunk.isEmpty {
                result.append(chunk)
                if result.count > 4 * 1024 * 1024 { throw ClientError(failure) }
            }
            guard exited.wait(timeout: .now() + timeout) == .success else { throw ClientError(failure) }
            let detail = await diagnosticText.value
            try Task.checkCancellation()
            guard process.terminationStatus == 0 else {
                if arguments.first == "login" || arguments.first == "renew" {
                    if detail.contains("Could not open the system browser") {
                        throw ClientError("Rexy couldn’t open your browser. Check your default browser and try again.")
                    }
                    if detail.contains("different account") {
                        throw ClientError("Sign in with the same ChatGPT account. The saved account has not changed.")
                    }
                    if detail.contains("callback expired") {
                        throw ClientError("Browser sign-in timed out. Start sign-in again and finish in the new tab.")
                    }
                    if detail.contains("sign-in was declined") {
                        throw ClientError("Sign-in was declined. Your saved connection is unchanged.")
                    }
                    if detail.contains("declined the authorization request") {
                        throw ClientError("ChatGPT requires a new sign-in. Choose Sign in again.")
                    }
                    if detail.contains("Could not reach the OpenAI authorization service") {
                        throw ClientError("Couldn’t reach ChatGPT. Check your network connection and retry.")
                    }
                }
                if arguments.first == "setup-models" {
                    if detail.contains("rejected the API key") { throw ClientError("The provider rejected the key. Replace it and retry.") }
                    if detail.contains("rate limiting") { throw ClientError("Rate limit reached. Check the provider’s usage limits before retrying.") }
                    if detail.contains("could not reach") { throw ClientError("Couldn’t reach the provider. Check your network connection.") }
                }
                throw ClientError(failure)
            }
            return result
        }
        return try await withTaskCancellationHandler {
            try await task.value
        } onCancel: {
            task.cancel()
            if process.isRunning { process.terminate() }
        }
    }
}

public enum SourceImage {
    public static func load(_ url: URL, server: URL) async throws -> Data {
        guard url.scheme == "https", url.absoluteString.utf8.count <= 2048 else {
            throw ClientError("Unsupported image address.")
        }
        return try await Helper.run(server, arguments: ["desktop-image"], environment: [:],
                                    input: Data(url.absoluteString.utf8), timeout: 20,
                                    failure: "Couldn’t load this image.")
    }
}
