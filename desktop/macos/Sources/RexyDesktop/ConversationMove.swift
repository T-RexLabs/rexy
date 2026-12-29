import RexyClient
import SwiftUI

/// A move starts a new server session under the destination's file authority.
/// Keep only the conversation text for display. Tools, approval IDs, credentials
/// and images stay in the source ledger.
struct EarlierChat: Codable, Identifiable {
    struct Line: Codable {
        let user: Bool
        let text: String
    }
    let id: String
    let path: String
    let name: String
    let title: String
    let pending: Int
    let lines: [Line]

    static let marker = "\n\nEarlier conversation for context only (previous project access has ended):\n"

    static func visibleText(_ text: String, prior: [EarlierChat]) -> String {
        let prompt = DesktopAction.userText(text)
        guard !prior.isEmpty, let markerRange = prompt.range(of: marker, options: .backwards),
              prompt[markerRange.upperBound...] == excerpt(prior) else { return text }
        return String(prompt[..<markerRange.lowerBound])
    }

    static func excerpt(_ prior: [EarlierChat]) -> String {
        let lines = prior.lazy.flatMap(\.lines).suffix(8).map { ($0.user ? "User: " : "Rexy: ") + $0.text }
        let bytes = lines.joined(separator: "\n").utf8.suffix(1800)
        return String(decoding: bytes.drop(while: { $0 & 0xC0 == 0x80 }), as: UTF8.self)
    }
}

extension DesktopModel {
    private func archiveURL(_ id: String, connection: String) throws -> URL {
        guard UUID(uuidString: id) != nil, !connection.isEmpty,
              connection.allSatisfy({ $0.isLetter || $0.isNumber || "-_".contains($0) }) else {
            throw ClientError("Invalid conversation reference.")
        }
        let base = try sessionsDirectory().deletingLastPathComponent()
            .appendingPathComponent("ConversationMoves", isDirectory: true)
            .appendingPathComponent(connection, isDirectory: true)
        return base.appendingPathComponent(id + ".json")
    }

    func earlierChats(_ id: String) throws -> [EarlierChat] {
        guard UUID(uuidString: id) != nil else { return [] }
        let file = try archiveURL(id, connection: connectionKey)
        guard FileManager.default.fileExists(atPath: file.path) else { return [] }
        return try JSONDecoder().decode([EarlierChat].self, from: Data(contentsOf: file))
    }

    func saveMove(to id: String, connection: String) async throws {
        guard let sessionID, let root, let workspace else { throw ClientError("Open the conversation first.") }
        // Fetch the final page even if the polling loop has not seen the last reply.
        var history = transcript
        var page: EventPage
        repeat {
            page = try await workspace.events(sessionID, after: history.cursor)
            history.receive(page)
        } while page.more
        let lines = history.messages.compactMap { event -> EarlierChat.Line? in
            guard let text = event.text, event.kind == "user" || event.kind == "assistant" else { return nil }
            let user = event.kind == "user"
            let message = user ? EarlierChat.visibleText(text, prior: previous) : text
            return EarlierChat.Line(user: user, text: message)
        }
        var entries = previous
        let pending = page.edits?.filter { $0.state == .pending }.count ?? review.pending
        if !lines.isEmpty || pending > 0 {
            entries.append(EarlierChat(id: sessionID, path: root.path, name: hasProject ? projectName : "Chats",
                                       title: title, pending: pending, lines: lines))
        }
        guard !entries.isEmpty else { return }
        guard connection == connectionKey else { throw ClientError("Keep the original provider when moving a chat.") }
        let file = try archiveURL(id, connection: connection)
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o700])
        try JSONEncoder().encode(entries).write(to: file, options: [.atomic])
    }

    // Display the exact excerpt before the first send. Never truncate the new request.
    var continuation: String {
        guard !offline, transcript.messages.isEmpty, !previous.isEmpty else { return "" }
        return EarlierChat.excerpt(previous)
    }
}

struct PreviousConversation: View {
    @EnvironmentObject private var model: DesktopModel

    let fonts: FlightDeck.TypeScale.Conversation

    var body: some View {
        ForEach(model.previous) { chat in
            // Scope row indices to their original session. In a shared lazy stack
            // every segment otherwise starts with the same row identifiers.
            VStack(alignment: .leading, spacing: 18) {
                HStack {
                    Text("Earlier in " + (chat.name == "No project" ? "Chats" : chat.name))
                    if chat.pending > 0 {
                        Button("Open original review") { model.openOriginalReview(chat) }
                    }
                    Hairline()
                }
                .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                ForEach(chat.lines.indices, id: \.self) { index in
                    let line = chat.lines[index]
                    if line.user {
                        Text(verbatim: line.text)
                            .padding(.vertical, 10).padding(.horizontal, 14)
                            .background(FlightDeck.panel, in: UnevenRoundedRectangle(
                                topLeadingRadius: 17, bottomLeadingRadius: 17,
                                bottomTrailingRadius: 5, topTrailingRadius: 17))
                            .padding(.leading, 48)
                            .frame(maxWidth: .infinity, alignment: .trailing)
                    } else {
                        VStack(alignment: .leading, spacing: TranscriptProse.spacing) {
                            RexyWordmark().foregroundStyle(FlightDeck.text)
                            Text(AssistantText.render(line.text, fonts: fonts))
                                .lineSpacing(fonts.lineSpacing)
                        }
                    }
                }
            }
            .font(fonts.body).textSelection(.enabled)
        }
        if !model.continuation.isEmpty {
            Toggle("Include recent messages with next reply", isOn: $model.includePrevious)
                .font(FlightDeck.TypeScale.secondary)
            DisclosureGroup("Preview context") {
                Text(verbatim: model.continuation).textSelection(.enabled)
            }
            .font(FlightDeck.TypeScale.secondary)
        }
    }
}
