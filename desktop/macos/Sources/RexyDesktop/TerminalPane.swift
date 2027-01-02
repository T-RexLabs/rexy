import SwiftUI
#if canImport(SwiftTerm)
import SwiftTerm
#endif

struct TerminalPane: View {
    @EnvironmentObject private var model: DesktopModel
    let session: TerminalSession
    @FocusState private var editingName: Bool
    @State private var naming = false
    @State private var name = ""

    private func rename() {
        session.rename(name)
        naming = false
    }

    var body: some View {
        #if canImport(SwiftTerm)
        VStack(spacing: 0) {
            if let capture = session.frozen {
                TerminalLinePicker(session: session, capture: capture)
            } else {
                HStack(spacing: 10) {
                    if naming {
                        TextField("Terminal name", text: $name)
                            .textFieldStyle(.roundedBorder)
                            .focused($editingName)
                            .onSubmit { rename() }
                            .onExitCommand { naming = false }
                            .task {
                                await Task.yield()
                                if !Task.isCancelled { editingName = true }
                            }
                        Button("Reset") { name = ""; rename() }
                            .help("Restore " + session.originalTitle)
                        Button("Cancel") { naming = false }
                        Button("Save") { rename() }.buttonStyle(.borderedProminent)
                    } else {
                        Button {
                            name = session.title
                            naming = true
                        } label: {
                            Label(session.shell, systemImage: "pencil").lineLimit(1)
                        }
                        .accessibilityLabel("Rename terminal")
                        .help("Rename terminal · Started in " + session.directory.path)
                        Spacer(minLength: 0)
                        Button { model.runCommand(.find) } label: { Image(systemName: "magnifyingglass") }
                            .iconControl("Find in Terminal")
                            .keyboardShortcut(DesktopCommand.find.info(model).shortcut)
                            .help("Find in terminal (⌘F)")
                        Button { model.runCommand(.terminalScreen) } label: {
                            Label("Attach screen", systemImage: "text.badge.plus")
                        }
                        .disabled(!DesktopCommand.terminalScreen.info(model).enabled)
                        .help("Review the visible terminal text before attaching it to chat")
                        Button { model.captureTerminal(selection: true) } label: {
                            Label("Annotate", systemImage: "bubble.left")
                        }
                        .disabled(!DesktopCommand.terminalLines.info(model).enabled)
                        .help("Comment on selected text or freeze the screen to pick lines")
                    }
                }
                .onChange(of: naming) {
                    guard !naming else { return }
                    if session.finding { model.findRequest = UUID() }
                    else if let view = session.view { view.window?.makeFirstResponder(view) }
                }
                .buttonStyle(ControlStyle())
                .paneToolbar()
                .font(FlightDeck.TypeScale.interface).foregroundStyle(FlightDeck.muted)
                Hairline()
                if session.finding {
                    TerminalFindBar(session: session)
                    Hairline()
                }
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
private struct TerminalFindBar: View {
    @EnvironmentObject private var model: DesktopModel
    @Bindable var session: TerminalSession
    @FocusState private var focused: Bool

    var body: some View {
        HStack(spacing: 6) {
            TextField("Find in terminal", text: $session.query)
                .textFieldStyle(.plain)
                .focused($focused)
                .onSubmit { session.find(previous: NSEvent.modifierFlags.contains(.shift)) }
                .onExitCommand { close() }
            Text(session.matchStatus).fixedSize().foregroundStyle(FlightDeck.muted)
            Button { session.find(previous: true) } label: { Image(systemName: "chevron.up") }
                .iconControl("Previous match", size: .compact).disabled(session.query.isEmpty)
            Button { session.find() } label: { Image(systemName: "chevron.down") }
                .iconControl("Next match", size: .compact).disabled(session.query.isEmpty)
            Button { close() } label: { Image(systemName: "xmark") }
                .iconControl("Close terminal search", size: .compact)
        }
        .padding(.horizontal, 12).padding(.vertical, 6)
        .font(FlightDeck.TypeScale.interface)
        .onChange(of: model.findRequest) { focused = true }
        .onChange(of: session.query) { session.find(reset: true) }
        .task {
            await Task.yield()
            if !Task.isCancelled { focused = true }
        }
    }

    private func close() {
        session.closeFind()
        if let view = session.view { view.window?.makeFirstResponder(view) }
    }
}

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
            .paneToolbar()
            Hairline()
            if capture.rows.allSatisfy({ $0.trimmingCharacters(in: .whitespaces).isEmpty }) {
                EmptyPane(title: "No output", icon: "terminal",
                    detail: "Return to the terminal and run a command.").centered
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
