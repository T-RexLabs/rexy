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

    var body: some View {
        VStack(spacing: 0) {
            addressBar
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
            Divider()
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
                        .background(FlightDeck.field)
                    }
                } else if browser.picking {
                    SelectionCanvas(tabID: tabID, surface: browser)
                }
            }
            .clipped()
            .frame(maxWidth: browser.width.limit)
            .frame(maxWidth: .infinity)
            .background(FlightDeck.background)
            Divider()
            footer
        }
        .onAppear { addressFocused = !browser.pageLoaded && !browser.loading }
        .onChange(of: model.tabs.focusAddress) { addressFocused = true }
        .onDisappear { browser.cancelLookup() }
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
                Image(systemName: "globe").foregroundStyle(FlightDeck.muted)
                TextField("Website address", text: $browser.address)
                    .focused($addressFocused)
                    .textFieldStyle(.plain)
                    .onSubmit { browser.navigate() }
                    .onExitCommand {
                        if let url = browser.webView.url { browser.address = url.absoluteString }
                        browser.issue = nil
                        addressFocused = false
                    }
                Button { browser.navigate() } label: { Image(systemName: "arrow.right.circle") }
                    .help("Go")
            }
            .padding(8)
            .background(FlightDeck.panel, in: RoundedRectangle(cornerRadius: 8))
            .overlay {
                RoundedRectangle(cornerRadius: 8)
                    .stroke(addressFocused ? FlightDeck.working : .clear)
                    .allowsHitTesting(false)
            }
            Button {
                addressFocused = false
                browser.picking.toggle()
            } label: {
                Label(browser.picking ? "Done" : "Annotate",
                      systemImage: browser.picking ? "checkmark" : "cursorarrow.rays")
                    .fixedSize()
                    .padding(8)
                    .foregroundStyle(browser.picking ? FlightDeck.background : FlightDeck.text)
                    .background(browser.picking ? FlightDeck.accent : FlightDeck.panel,
                                in: RoundedRectangle(cornerRadius: 8))
            }
            .disabled(!browser.pageLoaded)
            .accessibilityAddTraits(browser.picking ? .isSelected : [])
        }
        .buttonStyle(.plain)
        .padding(.horizontal, 14)
        .frame(height: 52)
    }

    private var footer: some View {
        HStack {
            Menu {
                Picker("Viewport", selection: $browser.width) {
                    ForEach(PreviewWidth.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                }
            } label: {
                Label(browser.width.rawValue, systemImage: browser.width.symbol)
            }
            .fixedSize()
            Spacer()
            if browser.picking, let selection = browser.history.current {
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
                Divider()
                Picker("Zoom", selection: $browser.zoom) {
                    ForEach([75, 90, 100, 110, 125, 150], id: \.self) { Text("\($0)%").tag($0) }
                }
            }
            .fixedSize()
            .help("Page zoom")
            .accessibilityLabel("Page zoom, \(browser.zoom) percent")
            Button {
                model.tabs.show(.changes)
            } label: {
                Label("\(model.annotations.count)", systemImage: "bubble.left")
            }
            .buttonStyle(.plain).help("Review annotations")
        }
        .menuStyle(.borderlessButton)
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
