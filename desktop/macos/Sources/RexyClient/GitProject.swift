import Foundation

/// Local routing data only. Another provider's chat contents stay in its history.
public struct PendingReview: Decodable, Hashable, Sendable {
    public let project: String
    public let connection: String?
    public let offline: Bool
    public let session: String

    public var provider: Provider? {
        guard let connection else { return nil }
        return Provider.allCases.first { connection == $0.rawValue || connection.hasPrefix($0.rawValue + "-") }
    }

    public var connectionName: String {
        guard let connection, let provider else { return "" }
        return String(connection.dropFirst(provider.rawValue.count + 1))
    }

    public var source: String {
        if offline { return "Offline" }
        guard let provider else { return connection ?? "Rexy configuration" }
        return connectionName.isEmpty ? provider.name : provider.name + " · " + connectionName
    }
}

/// Local branches only. No fetching, forcing, stash or hook execution.
public struct GitProject: Sendable {
    public let root: URL
    public let branch: String
    public let branches: [String]
    public let worktrees: [URL]
    public let changed: Set<String>

    static func git(_ root: URL, _ args: [String]) async throws -> String {
        let options = ["--no-optional-locks", "-C", root.path, "-c", "core.fsmonitor=false",
                       "-c", "core.hooksPath=/dev/null", "-c", "core.untrackedCache=false"]
        let data = try await Helper.run(URL(fileURLWithPath: "/usr/bin/git"), arguments: options + args,
            environment: ["PATH": "/usr/bin:/bin", "GIT_TERMINAL_PROMPT": "0"], timeout: 12,
            failure: "Git couldn’t complete the operation. Check the repository, branch and working tree.")
        return String(decoding: data, as: UTF8.self)
    }

    public static func read(_ root: URL) async throws -> Self {
        let path = try await git(root, ["rev-parse","--show-toplevel"]).dropLast()
        let base = URL(fileURLWithPath: String(path), isDirectory: true)
        let current = try await git(base, ["branch","--show-current"]).trimmingCharacters(in: .newlines)
        let list = try await git(base, ["for-each-ref","--format=%(refname:strip=2)","refs/heads"])
        let trees = try await git(base, ["worktree","list","--porcelain","-z"])
        let files = try await git(base, ["status","--porcelain=v1","-z","--no-renames","--untracked-files=normal"])
        let changed = files.split(separator: "\0").map { base.appendingPathComponent(String($0.dropFirst(3))).path }
        let worktrees = trees.split(separator: "\0").filter { $0.hasPrefix("worktree /") }
            .map { URL(fileURLWithPath: String($0.dropFirst(9)), isDirectory: true) }
        return Self(root: base, branch: current.isEmpty ? "Detached HEAD" : current,
                    branches: list.split(separator: "\n").map(String.init), worktrees: worktrees, changed: Set(changed))
    }

    public func pendingReviews(server: URL, sessions: URL) async throws -> [PendingReview] {
        let failure = "Couldn’t check proposals for this worktree. Refresh Git status before switching."
        let data = try await Helper.run(server,
            arguments: ["desktop-pending", "--worktree", root.path, "--sessions", sessions.path],
            environment: ["PATH": "/usr/bin:/bin"], timeout: 10, failure: failure)
        guard let pending = try? JSONDecoder().decode([PendingReview].self, from: data) else {
            throw ClientError(failure)
        }
        return pending
    }

    public func switchBranch(_ name: String, hasPendingEdits: () async throws -> Bool) async throws {
        let latest = try await Self.read(root)
        guard latest.branch == branch, latest.changed.isEmpty, latest.branches.contains(name), !name.hasPrefix("-") else {
            throw ClientError("Refresh Git status and commit or stash your changes before switching branches.")
        }
        guard try await !hasPendingEdits() else {
            throw ClientError("Resolve pending proposals in this worktree before switching branches.")
        }
        _ = try await Self.git(root, ["switch", "--no-guess", "--no-overwrite-ignore", name])
    }
}
