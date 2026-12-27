import Darwin
import SwiftUI
import RexyClient

@main
struct RexyDesktopApp: App {
    @StateObject private var model = DesktopModel()

    init() {
        // A server crash must surface as a failed write, not kill the GUI via SIGPIPE.
        signal(SIGPIPE, SIG_IGN)
    }

    var body: some Scene {
        Window("Rexy", id: "workspace") {
            WorkspaceWindow()
                .environmentObject(model)
                .tint(FlightDeck.accent)
                .foregroundStyle(FlightDeck.text)
                .preferredColorScheme(.dark)
                .frame(minWidth: 970, minHeight: 580)
        }
        .defaultSize(width: 1380, height: 860)
        .windowToolbarStyle(.unifiedCompact)
        .commands {
            CommandGroup(replacing: .newItem) {
                Button("Open Project Offline…") { model.chooseProject(offline: true) }
                    .keyboardShortcut("o")
                Button("Open with Configured Provider…") { model.chooseProject(offline: false) }
                Divider()
                Button("New Conversation") { model.select(UUID().uuidString) }
                    .keyboardShortcut("n")
                    .disabled(model.root == nil || model.connecting || model.sending)
            }
        }
    }
}

private struct WorkspaceWindow: View {
    @EnvironmentObject private var model: DesktopModel
    @State private var showWorkspace = true
    @State private var query = ""

    var body: some View {
        NavigationSplitView {
            VStack(alignment: .leading, spacing: 12) {
                Button {
                    model.select(UUID().uuidString)
                } label: {
                    Label("New chat", systemImage: "square.and.pencil")
                }
                .disabled(model.root == nil || model.connecting || model.sending)
                .buttonStyle(.plain)
                .padding(.horizontal, 14)

                TextField("Search conversations", text: $query)
                    .textFieldStyle(.roundedBorder)
                    .padding(.horizontal, 10)

                if let root = model.root {
                    Label(root.lastPathComponent, systemImage: "folder")
                        .font(.headline)
                        .lineLimit(1)
                        .padding(.horizontal, 14)
                }
                ScrollView {
                    LazyVStack(spacing: 3) {
                        ForEach(model.sessions.filter { query.isEmpty || $0.name.localizedCaseInsensitiveContains(query) }) { session in
                            Button {
                                model.select(session.id)
                            } label: {
                                Text(session.name)
                                    .lineLimit(1)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .padding(9)
                                    .background(model.sessionID == session.id ? FlightDeck.selection : .clear,
                                                in: RoundedRectangle(cornerRadius: 7))
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .padding(.horizontal, 8)
                }
                Divider()
                Menu {
                    Button("Open Project Offline…") { model.chooseProject(offline: true) }
                    Button("Open with Configured Provider…") { model.chooseProject(offline: false) }
                } label: {
                    Label("Open project", systemImage: "folder.badge.plus")
                }
                .disabled(model.connecting || model.sending)
                .padding([.horizontal, .bottom], 12)
            }
            .padding(.top, 16)
            .background(FlightDeck.panel)
            .navigationSplitViewColumnWidth(min: 185, ideal: 235, max: 310)
        } detail: {
            HSplitView {
                ConversationView()
                    .frame(minWidth: 320, idealWidth: 435)
                if showWorkspace {
                    InspectorWorkspace()
                        .id(model.root)
                        .frame(minWidth: 415, idealWidth: 710)
                }
            }
            .navigationTitle(model.root?.lastPathComponent ?? "Rexy Desktop")
            .toolbar {
                Button {
                    showWorkspace.toggle()
                } label: {
                    Label("Toggle workspace", systemImage: "sidebar.right")
                }
            }
        }
        .alert("Rexy Desktop", isPresented: Binding(
            get: { model.error != nil },
            set: { if !$0 { model.error = nil } }
        )) {
            Button("OK") { model.error = nil }
        } message: {
            Text(model.error ?? "")
        }
    }
}
