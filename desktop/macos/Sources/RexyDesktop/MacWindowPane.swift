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
            if window.needsAccessibility {
                accessibilityNotice
            } else if let issue = window.issue {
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
                VStack(spacing: 12) {
                    if window.source == nil, #available(macOS 15.2, *) {
                        Image(systemName: "macwindow.on.rectangle")
                            .font(FlightDeck.TypeScale.title)
                        Text("Choose a window to share")
                        Text("Switch to the app you want to share. Use the sharing button in its title bar and choose Share This Window.")
                            .foregroundStyle(FlightDeck.muted)
                            .multilineTextAlignment(.center)
                            .frame(maxWidth: 340)
                    } else {
                        ProgressView(window.source == nil ? "Finding windows…" : "Opening window…")
                    }
                    Button("Cancel") { window.stop() }
                }
                .padding()
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                welcome
            }
        }
        .onChange(of: window.surfaceID) { instruction = "" }
        .onDisappear {
            if window.inspectingControls { window.resume() }
            if window.active && window.frame == nil { window.stop() }
        }
    }

    private var accessibilityNotice: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top) {
                Text("Allow Rexy to use Accessibility to inspect controls. Your preview can stay open.")
                    .fixedSize(horizontal: false, vertical: true)
                Spacer()
                Button { window.needsAccessibility = false } label: { Image(systemName: "xmark") }
                    .buttonStyle(.plain).help("Dismiss")
            }
            Button("Open Accessibility Settings") { DesktopSettings.openPrivacy("Privacy_Accessibility") }
            Text("If Rexy is already on after a rebuild, remove the old entry and add this copy of Rexy.app.")
                .font(FlightDeck.TypeScale.caption)
                .foregroundStyle(FlightDeck.muted)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(12)
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            if AXIsProcessTrusted() { window.needsAccessibility = false }
        }
    }

    private var welcome: some View {
        ScrollView {
            VStack(spacing: 18) {
                Image(systemName: "macwindow.on.rectangle")
                    .font(.system(size: 42, weight: .light))
                    .foregroundStyle(FlightDeck.accent)
                Text("App Window").font(FlightDeck.TypeScale.title)
                Text("Choose a window to annotate or inspect. Select checkboxes, text fields or scroll bars to ask Rexy for changes.")
                    .multilineTextAlignment(.center)
                Button("Choose Window…") { window.choose() }
                    .buttonStyle(.borderedProminent).controlSize(.large)
                Text("The preview stays on this Mac. You review the proposed steps before they run.")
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
            if window.inspectingControls {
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
                    Button { window.inspectControls() } label: {
                        ViewThatFits(in: .horizontal) {
                            Label("Inspect", systemImage: "viewfinder").fixedSize()
                            Image(systemName: "viewfinder")
                        }
                    }
                    .accessibilityLabel("Inspect controls")
                    .help("Inspect controls on this Mac without changing them")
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
                    ForEach(window.control == nil ? observation.items : window.selectedItems) { box in
                        let rect = box.scaled(from: geometry.screen.size, to: size)
                        let number = window.selectedItems.firstIndex { $0.id == box.id }
                        let selected = number != nil
                        Button { window.selectControl(box.id) } label: {
                            RoundedRectangle(cornerRadius: 4)
                                .fill(FlightDeck.accent.opacity(selected ? 0.26 : 0.08))
                                .overlay(RoundedRectangle(cornerRadius: 4)
                                    .strokeBorder(FlightDeck.accent, lineWidth: selected ? 3 : 1))
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .overlay(alignment: .topLeading) {
                            if let number {
                                Text(String(number + 1)).font(FlightDeck.TypeScale.caption)
                                    .padding(.horizontal, 5).padding(.vertical, 2)
                                    .foregroundStyle(FlightDeck.background)
                                    .background(FlightDeck.accent, in: Circle())
                                    .offset(x: -6, y: -8)
                                    .accessibilityHidden(true)
                                    .allowsHitTesting(false)
                            }
                        }
                        .disabled(window.control != nil || !box.available)
                        .accessibilityLabel(box.summary)
                        .accessibilityValue(number.map { "Target \($0 + 1)" } ?? "")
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

    private var selectionSummary: String {
        if window.selectedItems.isEmpty { return "Select up to five highlighted controls." }
        return window.selectedItems.enumerated().map { "\($0.offset + 1)  \($0.element.summary)" }.joined(separator: "   ")
    }

    @ViewBuilder private var controlPanel: some View {
        if let request = window.control {
            if let plan = request.proposal {
                WindowPlanReview(window: window, request: request, plan: plan)
            } else {
                HStack {
                    ProgressView().controlSize(.small)
                    Text(request.status)
                    Spacer()
                }
            }
        } else if !window.selectedItems.isEmpty {
            if model.offline || model.localDraft {
                Text("Connect a provider to request a change.").foregroundStyle(FlightDeck.muted)
            } else {
                HStack {
                    TextField("What should Rexy do?", text: $instruction)
                        .focused($enteringInstruction)
                        .task {
                            await Task.yield()
                            enteringInstruction = true
                        }
                        .onSubmit { model.requestControls(instruction) }
                    Button("Ask Rexy") { model.requestControls(instruction) }
                        .disabled(!model.canRequestControls || instruction.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                let provider = model.provider?.name ?? model.catalog?.choices.current ?? "your provider"
                Text("Sends your request and control details to \(provider) in “\(model.title)”. Existing field text stays on this Mac.")
                    .foregroundStyle(FlightDeck.muted)
                    .font(FlightDeck.TypeScale.caption)
                    .lineLimit(3)
            }
        }
    }

    private var footer: some View {
        VStack(spacing: 8) {
            if window.inspectingControls {
                if window.control == nil {
                    HStack {
                        if window.observation == nil {
                            ProgressView().controlSize(.small)
                            Text("Finding controls…")
                        } else {
                            Text(selectionSummary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer()
                    }
                    .font(FlightDeck.TypeScale.interface)
                }
                controlPanel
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
                let frozen = window.frozen && window.control?.running != true
                Label(window.controlResult ?? (frozen ? "Frozen" : "Live"), systemImage: frozen ? "pause.circle" : "circle.fill")
                    .foregroundStyle(frozen ? FlightDeck.working : FlightDeck.success)
                if window.controlResult == nil, let geometry = window.geometry {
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

private struct WindowPlanReview: View {
    let window: MacWindowModel
    let request: WindowControlRequest
    let plan: EventPage.WindowPlan

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ViewThatFits(in: .vertical) {
                steps.fixedSize(horizontal: false, vertical: true)
                ScrollView { steps }.frame(height: 132)
            }
            .frame(maxHeight: 140, alignment: .bottom)
            .fixedSize(horizontal: false, vertical: true)
            HStack {
                Text(request.status).foregroundStyle(FlightDeck.muted)
                Spacer()
                if !request.running {
                    Button("Take over") { window.resume() }
                    Button(plan.steps.count == 1 ? "Allow once" : "Allow \(plan.steps.count) steps") {
                        window.approveControls()
                    }
                    .buttonStyle(.borderedProminent)
                } else if request.paused {
                    Button("Resume") { window.approveControls() }
                        .disabled(request.inFlight)
                        .buttonStyle(.borderedProminent)
                } else if plan.steps.count > 1 {
                    Button("Pause", systemImage: "pause.fill") { window.pauseControl() }
                }
            }
        }
        .font(FlightDeck.TypeScale.interface)
    }

    private var steps: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(plan.steps.indices, id: \.self) { index in
                let finished = index < request.completed
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Image(systemName: finished ? "checkmark.circle.fill" : "\(index + 1).circle")
                        .foregroundStyle(finished ? FlightDeck.success : FlightDeck.accent)
                    Text(verbatim: request.description(plan.steps[index]))
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .accessibilityElement(children: .combine)
                .accessibilityValue(finished ? "Verified" : "Pending")
            }
        }
    }
}
