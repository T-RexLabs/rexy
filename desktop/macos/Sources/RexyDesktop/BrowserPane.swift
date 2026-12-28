import RexyClient
import SwiftUI
import WebKit

private struct WebContent: NSViewRepresentable {
    let webView: WKWebView
    func makeNSView(context: Context) -> WKWebView { webView }
    func updateNSView(_ view: WKWebView, context: Context) {}
}

struct BrowserPane: View {
    @EnvironmentObject private var model: DesktopModel
    let tabID: UUID
    @Bindable var browser: BrowserModel
    @FocusState private var addressFocused: Bool
    @State private var inspecting = false
    @State private var reference: NSImage?
    @State private var compare = false

    var body: some View {
        VStack(spacing: 0) {
            addressBar
                .overlay(alignment: .bottomLeading) {
                    if browser.loading { ProgressView(value: browser.progress).progressViewStyle(.linear) }
                }
            if let issue = browser.issue {
                HStack {
                    Text(issue).lineLimit(2)
                    Spacer()
                    Button { browser.issue = nil } label: { Image(systemName: "xmark") }
                        .help("Dismiss")
                }
                .buttonStyle(.plain)
                .foregroundStyle(FlightDeck.warning)
                .padding(8)
            }
            Hairline()
            ZStack {
                WebContent(webView: browser.webView)
                    .allowsHitTesting(!browser.picking)
                    .accessibilityHidden(browser.picking)
                if !browser.pageLoaded {
                    if browser.loading {
                        ProgressView("Opening page…")
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                            .background(FlightDeck.field)
                    } else {
                        ContentUnavailableView {
                            Label(browser.issue == nil ? "Open a website" : "Couldn’t open this page",
                                  systemImage: browser.issue == nil ? "globe" : "exclamationmark.triangle")
                        } description: {
                            Text(browser.issue == nil ? "Enter a URL above or start a local server and open its address."
                                 : "Check the address and that the server is running.")
                        } actions: {
                            Button(browser.issue == nil ? "Open localhost:3000" : "Try Again") {
                                if browser.issue == nil { browser.address = "http://localhost:3000" }
                                browser.navigate()
                            }
                        }
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .background(FlightDeck.field)
                    }
                } else if browser.picking {
                    if browser.guides, let info = browser.layout, let target = browser.history.current, !target.isRegion {
                        LayoutGuides(info: info, target: target)
                    }
                    SelectionCanvas(tabID: tabID, surface: browser)
                }
            }
            .clipped()
            .frame(maxWidth: browser.width.limit)
            .frame(maxWidth: .infinity)
            .background(FlightDeck.background)
            Hairline()
            footer
        }
        .onAppear { addressFocused = !browser.pageLoaded && !browser.loading }
        .onChange(of: model.tabs.focusAddress) { addressFocused = true }
        .onDisappear { browser.cancelLookup(); if browser.previewing { browser.preview(nil) } }
        .sheet(isPresented: $compare) {
            VStack {
                HStack {
                    if let reference { Image(nsImage: reference).resizable().scaledToFit() }
                    ComparisonSnapshot(browser: browser)
                }
                Button("Done") { compare = false }.keyboardShortcut(.cancelAction)
            }.padding().frame(width: 840, height: 500)
        }
    }

    private var addressBar: some View {
        HStack(spacing: 10) {
            Button { browser.webView.goBack() } label: { Image(systemName: "chevron.left") }
                .disabled(!browser.canGoBack).help("Back")
            Button { browser.webView.goForward() } label: { Image(systemName: "chevron.right") }
                .disabled(!browser.canGoForward).help("Forward")
            Button {
                if browser.loading { browser.stopLoading() } else { browser.webView.reload() }
            } label: { Image(systemName: browser.loading ? "xmark" : "arrow.clockwise") }
                .disabled(!browser.loading && !browser.pageLoaded)
                .help(browser.loading ? "Stop loading" : "Reload")
                .accessibilityLabel(browser.loading ? "Stop loading" : "Reload")
            HStack {
                Image(systemName: !addressFocused && browser.webView.hasOnlySecureContent &&
                      browser.webView.url?.scheme == "https" && browser.address == browser.webView.url?.absoluteString
                      ? "lock" : "globe").foregroundStyle(FlightDeck.muted)
                TextField("Website address", text: $browser.address)
                    .font(FlightDeck.TypeScale.secondary)
                    .focused($addressFocused)
                    .opacity(addressFocused ? 1 : 0.001)
                    .overlay {
                        if !addressFocused {
                            Text(verbatim: browser.displayAddress).font(.body).lineLimit(1)
                                .truncationMode(.middle).allowsHitTesting(false)
                        }
                    }
                    .multilineTextAlignment(addressFocused ? .leading : .center)
                    .textFieldStyle(.plain)
                    .onSubmit { addressFocused = false; browser.navigate() }
                    .onKeyPress(.tab) {
                        guard !browser.address.isEmpty,
                              let match = browser.suggestions.first(where: { $0.localizedCaseInsensitiveContains(browser.address) })
                        else { return .ignored }
                        browser.address = match
                        return .handled
                    }
                    .onExitCommand {
                        if let url = browser.webView.url { browser.address = url.absoluteString }
                        browser.issue = nil
                        addressFocused = false
                    }
                Menu {
                    if let url = browser.webView.url, BrowserModel.allowed(url) {
                        Button("Copy Address") {
                            NSPasteboard.general.clearContents()
                            NSPasteboard.general.setString(url.absoluteString, forType: .string)
                        }
                        Button("Open in Default Browser") { NSWorkspace.shared.open(url) }
                    }
                    Divider()
                    ForEach(browser.suggestions, id: \.self) { origin in
                        Button(origin) { browser.address = origin; browser.navigate() }
                    }
                    Button("Clear Recent Sites") {
                        browser.suggestions = []
                        UserDefaults.standard.removeObject(forKey: "desktop.origins")
                    }
                } label: { Image(systemName: "ellipsis") }
                .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize().tint(FlightDeck.muted)
                .accessibilityLabel("Browser actions and recent sites")
            }
            .padding(8)
            .background(FlightDeck.background, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
            .overlay {
                RoundedRectangle(cornerRadius: FlightDeck.Radius.compact)
                    .stroke(addressFocused ? FlightDeck.working : .clear)
                    .allowsHitTesting(false)
            }
            Button {
                addressFocused = false
                browser.picking.toggle()
            } label: {
                Label("Annotate", systemImage: "cursorarrow")
                    .font(FlightDeck.TypeScale.secondary)
                    .fixedSize()
                    .padding(8)
                    .foregroundStyle(browser.picking ? FlightDeck.accent : FlightDeck.text)
                    .background(browser.picking ? FlightDeck.accent.opacity(0.1) : FlightDeck.panel,
                                in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
                    .overlay(RoundedRectangle(cornerRadius: FlightDeck.Radius.compact).strokeBorder(
                        browser.picking ? FlightDeck.accent.opacity(0.42) : .clear))
            }
            .help(browser.picking ? "Exit annotation mode" : "Annotate page")
            .disabled(!browser.pageLoaded)
            .accessibilityAddTraits(browser.picking ? .isSelected : [])
        }
        .buttonStyle(.plain)
        .font(FlightDeck.TypeScale.icon)
        .padding(.horizontal, 14)
        .frame(height: 46)
    }

    private var footer: some View {
        HStack {
            Menu {
                Button("Capture viewport for comparison") {
                    browser.webView.takeSnapshot(with: nil) { image, _ in reference = image }
                }
                if reference != nil {
                    Button("Compare with captured viewport") { compare = true }
                    Button("Clear capture") { reference = nil }
                }
                Picker("Viewport", selection: $browser.width) {
                    ForEach(PreviewWidth.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                }
            } label: {
                Label(browser.width.rawValue, systemImage: browser.width.symbol)
            }
            .fixedSize()
            Spacer()
            if browser.picking, let selection = browser.history.current {
                if let info = browser.layout, !selection.isRegion {
                    if let label = selection.localLabel {
                        Button { model.execute(.find(label)) } label: { Image(systemName: "doc.text.magnifyingglass") }
                            .buttonStyle(.plain).help("Find this text in project source")
                    }
                    Button { inspecting.toggle() } label: { Image(systemName: "ruler") }
                        .buttonStyle(.plain).help("Inspect layout and navigate the DOM")
                        .popover(isPresented: $inspecting) {
                            LayoutDetails(browser: browser, info: info, selection: selection)
                        }
                    if selection.offset != .zero || selection.proposedSize != nil {
                        Button(browser.previewing ? "Reset" : "Preview") {
                            browser.preview(browser.previewing ? nil : selection)
                        }.buttonStyle(.plain)
                    }
                }
                Button {
                    edit(selection)
                } label: {
                    Label("Note · \(selection.tag)", systemImage: "plus.bubble")
                        .foregroundStyle(FlightDeck.accent).lineLimit(1)
                }
                .buttonStyle(.plain)
            }
            Spacer()
            Menu("\(browser.zoom)%") {
                Button("Reset to Actual Size") { browser.zoom = 100 }
                    .keyboardShortcut("0")
                    .disabled(browser.zoom == 100)
                Hairline()
                Picker("Zoom", selection: $browser.zoom) {
                    ForEach([75, 90, 100, 110, 125, 150], id: \.self) { Text("\($0)%").tag($0) }
                }
            }
            .fixedSize()
            .help("Page zoom")
            .accessibilityLabel("Page zoom, \(browser.zoom) percent")
            Button {
                model.showNotes()
            } label: {
                Label("\(model.annotations.count)", systemImage: "bubble.left")
            }
            .buttonStyle(.plain).help("Review annotations")
        }
        .menuStyle(.borderlessButton).tint(FlightDeck.muted)
        .menuIndicator(.hidden)
        .fixedSize(horizontal: false, vertical: true)
        .font(.callout)
        .foregroundStyle(FlightDeck.muted)
        .padding(.horizontal, 14)
        .frame(height: 36)
    }

    private func edit(_ selection: SurfaceSelection) {
        model.editor = Annotation(tabID: tabID, surfaceID: browser.surfaceID,
                                  selection: selection, origin: browser.webView.url)
    }
}

private struct ComparisonSnapshot: View {
    let browser: BrowserModel
    @State private var snapshot: NSImage?
    var body: some View {
        Group {
            if let snapshot { Image(nsImage: snapshot).resizable().scaledToFit() }
            else { Text("Current viewport unavailable") }
        }
        .frame(maxWidth: .infinity)
        .onAppear { browser.webView.takeSnapshot(with: nil) { image, _ in snapshot = image } }
    }
}
