import SwiftUI
#if canImport(SwiftTerm)
import SwiftTerm
#endif

struct TerminalPane: View {
    @EnvironmentObject private var model: DesktopModel
    let session: TerminalSession

    var body: some View {
        #if canImport(SwiftTerm)
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                if let prompt = session.selectionPrompt {
                    Text(prompt).foregroundStyle(FlightDeck.accent).lineLimit(2)
                } else {
                    Text(session.shell).lineLimit(1)
                        .help("Local shell started in " + session.directory.path)
                }
                Spacer(minLength: 0)
                Group {
                    if session.selectionPrompt != nil {
                        Button("Cancel") { session.selectionPrompt = nil }
                    } else {
                        Button { model.runCommand(.terminalScreen) } label: {
                            Label("Attach screen", systemImage: "text.badge.plus")
                        }
                        .help("Review the visible terminal text before attaching it to chat")
                        Button { model.captureTerminal(selection: true) } label: {
                            Label("Annotate", systemImage: "bubble.left")
                        }
                        .help("Select terminal text to add a comment")
                    }
                }
                .disabled(session.selectionPrompt == nil && !DesktopCommand.terminalScreen.info(model).enabled)
                .buttonStyle(ControlStyle())
            }
            .padding(.horizontal, 12).frame(height: 44)
            .font(FlightDeck.TypeScale.interface).foregroundStyle(FlightDeck.muted)
            Hairline()
            if let view = session.view {
                ShellHost(view: view).id(ObjectIdentifier(view))
                    .padding(8).background(FlightDeck.background)
            } else {
                Spacer()
            }
            if let result = session.result {
                HStack {
                    Text(result)
                    Spacer()
                    Button("Restart") { session.start() }
                }
                .font(FlightDeck.TypeScale.interface).padding(10)
            }
        }
        .onAppear {
            if session.view == nil { session.start() }
            session.onSelection = { [weak session, weak model] in
                guard let session, session.selectionPrompt != nil,
                      model?.tabs.activeTerminal === session else { return }
                model?.captureTerminal(selection: true)
            }
        }
        .onDisappear {
            session.selectionPrompt = nil
            session.onSelection = nil
        }
        #else
        EmptyView()
        #endif
    }
}

#if canImport(SwiftTerm)
private struct ShellHost: NSViewRepresentable {
    let view: LocalProcessTerminalView

    func makeNSView(context: Context) -> LocalProcessTerminalView {
        return view
    }

    func updateNSView(_ nsView: LocalProcessTerminalView, context: Context) {}
}
#endif
