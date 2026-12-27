import Foundation

/// A dedicated desktop server never connects to or replaces a terminal supervisor.
public actor Workspace {
    // Foundation can shorten /private/var to /var while Rust canonicalizes the same path.
    // Compare the opened directory's filesystem identity, including its volume.
    struct DirectoryID: Equatable {
        private let device: UInt64
        private let inode: UInt64

        init(_ url: URL) throws {
            let path = url.resolvingSymlinksInPath().path
            let attributes = try FileManager.default.attributesOfItem(atPath: path)
            guard attributes[.type] as? FileAttributeType == .typeDirectory,
                  let volume = attributes[.systemNumber] as? NSNumber,
                  let number = attributes[.systemFileNumber] as? NSNumber else {
                throw ClientError("Cannot identify the selected project directory.")
            }
            device = volume.uint64Value
            inode = number.uint64Value
        }
    }

    private struct ServerInfo: Decodable {
        let version: Int
        let workspace: String
    }

    private struct Opened: Decodable {
        let session: String
    }

    private struct Admission: Decodable {
        let messageId: String
    }

    private struct Events: Encodable {
        let session: String
        let after: Int64
    }

    private let connection: Connection
    private var ready = Set<String>()

    private init(connection: Connection) {
        self.connection = connection
    }

    public static func connect(
        binary: URL, root: URL, state: URL, offline: Bool
    ) async throws -> Workspace {
        let root = root.resolvingSymlinksInPath()
        let selected = try DirectoryID(root)
        let channel = try Connection(binary: binary, workspace: root, state: state, offline: offline)
        do {
            let server: ServerInfo = try await channel.call("initialize", ["version": 7])
            guard server.version == 7, try DirectoryID(URL(fileURLWithPath: server.workspace)) == selected else {
                throw ClientError("The server opened a different project or protocol version.")
            }
            return Workspace(connection: channel)
        } catch {
            await channel.close()
            throw error
        }
    }

    public func sessions() async throws -> [Session] {
        try await connection.call("session.catalog", Optional<String>.none)
    }

    public func open(_ id: String) async throws {
        let result: Opened = try await connection.call("session.open", ["session": id])
        guard result.session == id else {
            throw ClientError("The server opened a different session.")
        }
        // New Rust sessions default to Work. Never admit a desktop prompt until Plan is confirmed.
        let mode: String = try await connection.call("session.mode", ["session": id, "mode": "plan"])
        guard mode == "plan" else {
            throw ClientError("This session is unavailable in Plan mode.")
        }
        ready.insert(id)
    }

    public func send(_ prompt: Prompt, to id: String) async throws {
        guard ready.contains(id) else {
            throw ClientError("Open the conversation in Plan mode before sending.")
        }
        let receipt: Admission = try await connection.call("session.send", [
            "session": id, "message_id": prompt.id, "text": prompt.text
        ])
        guard receipt.messageId == prompt.id else {
            throw ClientError("Message admission could not be confirmed.")
        }
    }

    public func events(_ id: String, after cursor: Int64) async throws -> EventPage {
        try await connection.call("session.events", Events(session: id, after: cursor))
    }

    public func close() async {
        ready.removeAll()
        await connection.close()
    }
}
