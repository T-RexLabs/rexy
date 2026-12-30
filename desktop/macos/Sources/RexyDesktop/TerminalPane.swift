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
            if let capture = session.frozen {
                TerminalLinePicker(session: session, capture: capture)
            } else {
                HStack(spacing: 10) {
                    Text(session.shell).lineLimit(1)
                        .help("Local shell started in " + session.directory.path)
                    Spacer(minLength: 0)
                    Button { model.runCommand(.terminalScreen) } label: {
                        Label("Attach screen", systemImage: "text.badge.plus")
                    }
                    .help("Review the visible terminal text before attaching it to chat")
                    Button { model.captureTerminal(selection: true) } label: {
                        Label("Annotate", systemImage: "bubble.left")
                    }
                    .help("Comment on selected text or freeze the screen to pick lines")
                }
                .disabled(!DesktopCommand.terminalScreen.info(model).enabled)
                .buttonStyle(ControlStyle())
                .padding(.horizontal, 12).frame(height: 44)
                .font(FlightDeck.TypeScale.interface).foregroundStyle(FlightDeck.muted)
                Hairline()
                if let view = session.view {
                    ShellHost(view: view).id(ObjectIdentifier(view))
                        .padding(8).background(FlightDeck.background)
                        .onAppear {
                            let owner = session
                            let desktop = model
                            owner.annotateSelection = { [weak owner, weak desktop] text in
                                guard let owner else { return }
                                desktop?.reviewTerminal(text, in: owner)
                            }
                        }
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
        }
        .onAppear { if session.view == nil { session.start() } }
        .onDisappear { session.annotateSelection = nil }
        #else
        EmptyView()
        #endif
    }
}

#if canImport(SwiftTerm)
private struct TerminalLinePicker: View {
    @EnvironmentObject private var model: DesktopModel
    let session: TerminalSession
    @Bindable var capture: TerminalLines
    @FocusState private var focused: Bool

    var body: some View {
        let empty = !capture.hasOutput
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                Label("Frozen", systemImage: "snowflake").foregroundStyle(FlightDeck.accent)
                    .help("The terminal continues in the background")
                Spacer(minLength: 0)
                Button("Back to live") { session.frozen = nil }.buttonStyle(ControlStyle())
                Button("Review") { review() }
                    .buttonStyle(.borderedProminent)
                    .disabled(empty || !DesktopCommand.terminalLines.info(model).enabled)
            }
            .padding(.horizontal, 12).frame(height: 44)
            Hairline()
            if capture.rows.allSatisfy({ $0.trimmingCharacters(in: .whitespaces).isEmpty }) {
                ContentUnavailableView("No output", systemImage: "terminal",
                                       description: Text("Return to the terminal and run a command."))
            } else {
                List(capture.rows.indices, id: \.self, selection: $capture.selected) { index in
                    HStack(alignment: .firstTextBaseline, spacing: 12) {
                        Text(String(index + 1)).frame(width: 30, alignment: .trailing)
                            .foregroundStyle(.secondary)
                        Text(verbatim: capture.rows[index])
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .font(FlightDeck.TypeScale.code)
                    .contentShape(Rectangle()).tag(index)
                }
                .listStyle(.plain).scrollContentBackground(.hidden).focused($focused)
                .onKeyPress(.return) {
                    guard !empty else { return .ignored }
                    review()
                    return .handled
                }
                Hairline()
                VStack(alignment: .leading, spacing: 4) {
                    if capture.oversized && capture.selected.isEmpty {
                        Text("The screen exceeds the message limit. Pick fewer lines.").foregroundStyle(FlightDeck.warning)
                    }
                    Text("\(capture.label) · Shift for a range, ⌘ for individual lines")
                        .foregroundStyle(FlightDeck.muted)
                }.padding(12)
            }
        }
        .font(FlightDeck.TypeScale.interface).background(FlightDeck.background)
        .onExitCommand { session.frozen = nil }
        .task {
            // Wait until the list has replaced the terminal in the window.
            await Task.yield()
            if !Task.isCancelled { focused = true }
        }
    }

    private func review() {
        guard session.frozen === capture else { return }
        model.reviewTerminal(capture.excerpt, in: session, lines: capture.label)
    }
}

private struct ShellHost: NSViewRepresentable {
    let view: LocalProcessTerminalView

    func makeNSView(context: Context) -> LocalProcessTerminalView { view }
    func updateNSView(_ nsView: LocalProcessTerminalView, context: Context) {}
}
#endif
