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
        if arguments.first == "setup-models" { process.standardError = stdout }
        process.standardInput = stdin
        let task = Task.detached(priority: .userInitiated) {
            guard !Task.isCancelled else { throw CancellationError() }
            try process.run()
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
                process.waitUntilExit()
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
            process.waitUntilExit()
            try Task.checkCancellation()
            guard process.terminationStatus == 0 else {
                if arguments.first == "setup-models" {
                    let detail = String(decoding: result, as: UTF8.self)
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
