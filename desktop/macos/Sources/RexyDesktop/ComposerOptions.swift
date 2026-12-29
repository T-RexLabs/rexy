import RexyClient
import SwiftUI

struct ComposerOptions: Equatable {
    var goal = ""
    var plan = false

    private static let planRequest = "\n\nOutline a step-by-step plan. Ask about missing requirements before taking action."

    static func caption(_ message: String) -> String? {
        let prompt = DesktopAction.userText(message)
        guard prompt.hasSuffix(planRequest) else { return ReviewRequest.chatCaption(message) }
        let request = String(prompt.dropLast(planRequest.count))
        return (ReviewRequest.chatCaption(request) ?? request) + "\n\nPlan requested"
    }

    func applying(to request: String) -> String {
        guard !request.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return request }
        var text = request
        if !goal.isEmpty { text += "\n\nConversation goal: " + goal }
        if plan { text += Self.planRequest }
        return text
    }
}
