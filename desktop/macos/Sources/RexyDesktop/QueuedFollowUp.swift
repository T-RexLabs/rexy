import RexyClient

/// The draft stays editable. Only an unchanged draft in the same live chat
/// may follow the request the user was watching when they pressed Return.
struct QueuedFollowUp {
    let source: Int64
    let text: String
    let images: [String]
    let access: FileAccess
    let model: String?
    let connection: String?

    func canDeliver(after transcript: Transcript, text: String, images: [String],
                    access: FileAccess, model: String?, connection: String?) -> Bool {
        guard self.text == text, self.images == images, self.access == access,
              self.model == model, self.connection == connection,
              transcript.messages.last(where: { $0.kind == "user" })?.sequence == source,
              let reply = transcript.messages.last else { return false }
        return reply.kind == "assistant" && reply.sequence > source
    }
}
