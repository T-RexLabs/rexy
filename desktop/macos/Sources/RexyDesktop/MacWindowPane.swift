import ApplicationServices
import ScreenCaptureKit
import SwiftUI
import RexyClient

struct MacWindowPane: View {
    @EnvironmentObject private var model: DesktopModel
    let tabID: UUID
    let window: MacWindowModel
    @State private var sampling = false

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
        .onDisappear {
            if window.active && window.frame == nil { window.stop() }
        }
    }

    private var welcome: some View {
        ScrollView {
            VStack(spacing: 18) {
                Image(systemName: "macwindow.on.rectangle")
                    .font(.system(size: 42, weight: .light))
                    .foregroundStyle(FlightDeck.accent)
                Text("Annotate an app window").font(FlightDeck.TypeScale.title)
                Text("Choose one running window to preview here. Freeze it to mark a region or use Accessibility to select controls.")
                    .multilineTextAlignment(.center)
                Button("Choose Window…") { window.choose() }
                    .buttonStyle(.borderedProminent).controlSize(.large)
                Text("The preview stays on this Mac. Only attached notes and their geometry go into your message.")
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
            Button {
                NSRunningApplication(processIdentifier: source.pid)?.activate(options: [])
            } label: { Image(systemName: "arrow.up.forward.app") }
            .buttonStyle(.plain).help("Show original app")
            Spacer(minLength: 0)
            Button(window.frozen ? "Resume" : "Freeze",
                   systemImage: window.frozen ? "play.fill" : "pause.fill") {
                if window.frozen { window.resume() } else { window.freeze() }
            }
            Button(window.picking ? "Done" : "Annotate", systemImage: "pencil.tip") {
                if window.picking { window.picking = false } else { window.annotate() }
            }
            .buttonStyle(.borderedProminent)
        }
        .padding(.horizontal, 12)
        .frame(height: 48)
    }

    private func preview(_ geometry: WindowGeometry) -> some View {
        GeometryReader { proxy in
            let size = geometry.fitted(in: proxy.size)
            ZStack {
                WindowPixels(window: window)
                if window.picking {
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

    private var footer: some View {
        VStack(spacing: 8) {
            if window.picking && window.controls == nil {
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
