import ApplicationServices
import ScreenCaptureKit
import SwiftUI
import RexyClient

struct MacWindowPane: View {
    @EnvironmentObject private var model: DesktopModel
    let tabID: UUID
    let window: MacWindowModel
    @State private var sampling = false
    @State private var instruction = ""
    @FocusState private var enteringInstruction: Bool

    var body: some View {
        VStack(spacing: 0) {
            if let issue = window.issue {
                HStack {
                    Text(issue).fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    Button { window.issue = nil } label: { Image(systemName: "xmark") }
                        .buttonStyle(.plain).help("Dismiss")
                }
                .foregroundStyle(FlightDeck.warning)
                .padding(12)
            }
            if let source = window.source, let geometry = window.geometry {
                toolbar(source)
                Divider()
                preview(geometry)
                if window.picking {
                    AnnotationPalette(surface: window)
                        .padding(.bottom, 10)
                        .frame(maxWidth: .infinity)
                        .background(FlightDeck.background)
                }
                Divider()
                footer
            } else if !window.choices.isEmpty {
                windowList
            } else if window.active {
                ProgressView(window.source == nil ? "Choose an app window…" : "Opening window…")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                Button("Cancel") { window.stop() }.padding()
            } else {
                welcome
            }
        }
        .onChange(of: window.surfaceID) { instruction = "" }
        .onChange(of: window.selectedBox?.id) { instruction = "" }
        .onDisappear {
            if window.inspectingCheckboxes { window.resume() }
            if window.active && window.frame == nil { window.stop() }
        }
    }

    private var welcome: some View {
        ScrollView {
            VStack(spacing: 18) {
                Image(systemName: "macwindow.on.rectangle")
                    .font(.system(size: 42, weight: .light))
                    .foregroundStyle(FlightDeck.accent)
                Text("App Window").font(FlightDeck.TypeScale.title)
                Text("Choose a window to annotate or inspect. Select a checkbox to ask Rexy to change it.")
                    .multilineTextAlignment(.center)
                Button("Choose Window…") { window.choose() }
                    .buttonStyle(.borderedProminent).controlSize(.large)
                Text("The preview stays on this Mac. You review each checkbox change before it runs.")
                    .font(FlightDeck.TypeScale.secondary).foregroundStyle(FlightDeck.muted)
                    .multilineTextAlignment(.center)
                Divider()
                DisclosureGroup("Inspect without sharing a window", isExpanded: $sampling) {
                    if sampling { MacPicker(tabID: tabID) }
                }
            }
            .frame(maxWidth: 350)
            .padding(28)
            .frame(maxWidth: .infinity)
        }
    }

    private var windowList: some View {
        VStack(alignment: .leading) {
            HStack {
                Text("Choose one window").font(FlightDeck.TypeScale.label)
                Spacer()
                Button("Cancel") { window.stop() }
            }
            List(window.choices, id: \.windowID) { choice in
                Button {
                    window.share(choice)
                } label: {
                    HStack {
                        Image(systemName: "macwindow")
                        Text(choice.owningApplication?.applicationName ?? "App")
                        Text(choice.title ?? "").foregroundStyle(FlightDeck.muted).lineLimit(1)
                        Spacer()
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
        .padding()
    }

    private func toolbar(_ source: WindowSource) -> some View {
        HStack(spacing: 10) {
            Button { window.choose() } label: {
                Label(source.name, systemImage: "macwindow").lineLimit(1)
                Image(systemName: "chevron.down").font(FlightDeck.TypeScale.caption)
            }
            .buttonStyle(.plain)
            .help("Stop sharing and choose another window")
            if window.inspectingCheckboxes {
                Spacer()
                Label(window.control == nil ? "Inspect" : "Control", systemImage: "eye")
                    .foregroundStyle(FlightDeck.working)
                Button(window.control == nil ? "Done" : "Stop") { window.resume() }.keyboardShortcut(.cancelAction)
            } else {
                Button {
                    NSRunningApplication(processIdentifier: source.pid)?.activate(options: [])
                } label: { Image(systemName: "arrow.up.forward.app") }
                .buttonStyle(.plain).help("Show original app")
                Spacer(minLength: 0)
                if !window.frozen {
                    Button { window.inspectCheckboxes() } label: {
                        ViewThatFits(in: .horizontal) {
                            Label("Inspect", systemImage: "viewfinder").fixedSize()
                            Image(systemName: "viewfinder")
                        }
                    }
                    .accessibilityLabel("Inspect checkboxes")
                    .help("Inspect checkboxes on this Mac without changing them")
                }
                Button(window.frozen ? "Resume" : "Freeze",
                       systemImage: window.frozen ? "play.fill" : "pause.fill") {
                    if window.frozen { window.resume() } else { window.freeze() }
                }
                Button(window.picking ? "Done" : "Annotate", systemImage: "pencil.tip") {
                    if window.picking { window.picking = false } else { window.annotate() }
                }
                .buttonStyle(.borderedProminent)
            }
        }
        .padding(.horizontal, 12)
        .frame(height: 48)
    }

    private func preview(_ geometry: WindowGeometry) -> some View {
        GeometryReader { proxy in
            let size = geometry.fitted(in: proxy.size)
            ZStack {
                WindowPixels(window: window)
                if let observation = window.observation {
                    ForEach(observation.boxes) { box in
                        let rect = box.scaled(from: geometry.screen.size, to: size)
                        let selected = window.selectedBox?.id == box.id
                        Button { window.selectCheckbox(box.id) } label: {
                            RoundedRectangle(cornerRadius: 4)
                                .fill(FlightDeck.accent.opacity(selected ? 0.26 : 0.08))
                                .overlay(RoundedRectangle(cornerRadius: 4)
                                    .strokeBorder(FlightDeck.accent, lineWidth: selected ? 3 : 1))
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .disabled(window.control != nil)
                        .accessibilityLabel(box.summary)
                        .accessibilityAddTraits(selected ? .isSelected : [])
                        .frame(width: rect.width, height: rect.height)
                        .position(x: rect.midX, y: rect.midY)
                    }
                } else if window.picking {
                    SelectionCanvas(tabID: tabID, surface: window, floatingTools: false)
                        .onAppear { window.sizeChanged(size) }
                }
            }
            .frame(width: size.width, height: size.height)
            .position(x: proxy.size.width / 2, y: proxy.size.height / 2)
        }
        .padding(12)
        .clipped()
        .background(FlightDeck.background)
    }

    @ViewBuilder private var checkboxPanel: some View {
        if let request = window.control {
            HStack {
                if request.proposal == nil || request.executing {
                    ProgressView().controlSize(.small)
                }
                Text(request.status).fixedSize(horizontal: false, vertical: true)
                Spacer()
                if request.proposal != nil && !request.executing {
                    Button("Take over") { window.resume() }
                    Button("Allow once") { window.approveCheckbox() }.buttonStyle(.borderedProminent)
                }
            }
        } else if let box = window.selectedBox, box.canPress {
            if model.offline || model.localDraft {
                Text("Connect a provider to request a change.").foregroundStyle(FlightDeck.muted)
            } else {
                HStack {
                    TextField("What should Rexy do?", text: $instruction)
                        .focused($enteringInstruction)
                        .onAppear { enteringInstruction = true }
                        .onSubmit { model.requestCheckbox(instruction) }
                    Button("Ask Rexy") { model.requestCheckbox(instruction) }
                        .disabled(!model.canRequestCheckbox || instruction.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                let provider = model.provider?.name ?? model.catalog?.choices.current ?? "your provider"
                Text("Shares your request and checkbox state with \(provider) in “\(model.title)”.")
                    .foregroundStyle(FlightDeck.muted)
                    .font(FlightDeck.TypeScale.caption)
                    .lineLimit(3)
            }
        }
    }

    private var footer: some View {
        VStack(spacing: 8) {
            if window.inspectingCheckboxes {
                if window.control == nil {
                    HStack {
                        if window.observation == nil {
                            ProgressView().controlSize(.small)
                            Text("Finding checkboxes…")
                        } else {
                            Text(window.selectedBox?.summary ?? "Select a highlighted checkbox to inspect it.")
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer()
                    }
                    .font(FlightDeck.TypeScale.interface)
                }
                checkboxPanel
            } else if window.picking && window.controls == nil {
                HStack {
                    if window.inspecting {
                        ProgressView().controlSize(.small)
                        Text("Looking for controls…")
                    } else {
                        Text("Drag a region or press C to comment anywhere.")
                        Spacer()
                        if !AXIsProcessTrusted() {
                            Button("Enable controls…") { window.enableControls() }
                        }
                    }
                }
                .font(FlightDeck.TypeScale.secondary)
            }
            HStack {
                Label(window.frozen ? "Frozen" : "Live", systemImage: window.frozen ? "pause.circle" : "circle.fill")
                    .foregroundStyle(window.frozen ? FlightDeck.working : FlightDeck.success)
                if let geometry = window.geometry {
                    let size = geometry.screen.size
                    Text("\(Int(size.width)) × \(Int(size.height)) pt")
                        .foregroundStyle(FlightDeck.muted).monospacedDigit()
                }
                Spacer()
                if window.picking, let value = window.history.current {
                    Button("Note", systemImage: "plus.bubble") {
                        model.editor = window.annotation(tabID: tabID, selection: value)
                    }
                }
                Button {
                    model.showNotes()
                } label: {
                    Label("\(model.annotations.count)", systemImage: "bubble.left")
                }
                .buttonStyle(.plain)
                .help("Review annotations")
                Button("Stop Sharing") { window.stop() }
            }
        }
        .padding(12)
    }
}

// Observe incoming pixels only here so the toolbar and footer don't rebuild at video cadence.
private struct WindowPixels: View {
    let window: MacWindowModel

    var body: some View {
        if let frame = window.frame {
            Image(decorative: frame.image, scale: 1)
                .resizable()
                .allowsHitTesting(false)
        }
    }
}
