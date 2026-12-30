import SwiftUI

struct PreviewComparison: View {
    let browser: BrowserModel
    @Environment(\.dismiss) private var dismiss
    @State private var reference: Reference
    @State private var current: PreviewFrame?
    @State private var loading = true
    @State private var sideBySide = true
    @State private var split: CGFloat = 0.5

    private enum Reference: String, CaseIterable {
        case previous = "Last change"
        case original = "Original"
        case manual = "Captured"
    }

    init(browser: BrowserModel) {
        self.browser = browser
        let images = browser.historyImages
        let initial: Reference
        if images.latest != nil, images.previous != nil { initial = .previous }
        else if images.latest != nil, images.original != nil { initial = .original }
        else { initial = .manual }
        _reference = State(initialValue: initial)
    }

    private func image(for reference: Reference) -> PreviewFrame? {
        let images = browser.historyImages
        switch reference {
        case .previous: return images.latest == nil ? nil : images.previous
        case .original: return images.latest == nil ? nil : images.original
        case .manual: return images.manual
        }
    }

    private var references: [Reference] {
        Reference.allCases.filter { ref in
            guard let frame = image(for: ref) else { return false }
            return ref != .original || frame.id != image(for: .previous)?.id
        }
    }

    var body: some View {
        VStack(spacing: 14) {
            HStack(spacing: 12) {
                Text("Compare").font(FlightDeck.TypeScale.heading)
                if references.count > 1 {
                    Picker("Compare with", selection: $reference) {
                        ForEach(references, id: \.self) { ref in Text(ref.rawValue).tag(ref) }
                    }.labelsHidden().pickerStyle(.segmented).fixedSize()
                }
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }
            if let before = image(for: reference),
               let after = reference == .manual ? current : browser.historyImages.latest {
                comparison(before, after)
            } else if loading {
                ProgressView("Capturing viewport…").frame(maxHeight: .infinity)
            } else {
                ContentUnavailableView("Comparison unavailable", systemImage: "rectangle.split.2x1",
                    description: Text("Return to the page and capture a new viewport."))
            }
            HStack {
                Label("Kept in this tab only", systemImage: "lock")
                Spacer()
                Button("Clear comparison") {
                    browser.clearComparison()
                    dismiss()
                }
            }
            .font(FlightDeck.TypeScale.secondary)
            .foregroundStyle(FlightDeck.muted)
        }
        .padding(18)
        .frame(width: 900, height: 562)
        .background(FlightDeck.background)
        .task {
            if browser.historyImages.manual != nil {
                current = await PreviewFrame.capture(browser.webView, automatic: false)
            }
            loading = false
        }
        .onChange(of: browser.historyImages.generation) { dismiss() }
    }

    @ViewBuilder private func comparison(_ before: PreviewFrame, _ after: PreviewFrame) -> some View {
        let matched = before.position.aligns(with: after.position)
        let left = reference == .previous ? "Before" : reference.rawValue
        let right = reference == .manual ? "Current" : "After"
        HStack {
            Text(left).fontWeight(.semibold)
            Text(before.position.caption).foregroundStyle(FlightDeck.muted)
            Spacer()
            if matched {
                Picker("Layout", selection: $sideBySide) {
                    Text("Side by side").tag(true)
                    Text("Divider").tag(false)
                }.labelsHidden().pickerStyle(.segmented).fixedSize()
            } else {
                Text("Different size, zoom or scroll position").foregroundStyle(FlightDeck.warning)
            }
            Spacer()
            Text(after.position.caption).foregroundStyle(FlightDeck.muted)
            Text(right).fontWeight(.semibold)
        }
        .font(FlightDeck.TypeScale.secondary)
        Group {
            if matched && !sideBySide {
                GeometryReader { proxy in
                    let size = before.image.size
                    let scale = min(proxy.size.width / size.width, proxy.size.height / size.height)
                    divider(before, after, size: CGSize(width: size.width * scale, height: size.height * scale))
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            } else {
                HStack(spacing: 8) {
                    ForEach([before, after]) { frame in
                        Image(nsImage: frame.image).resizable().scaledToFit()
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(FlightDeck.field, in: RoundedRectangle(cornerRadius: FlightDeck.Radius.row))
    }

    private func divider(_ before: PreviewFrame, _ after: PreviewFrame, size: CGSize) -> some View {
        let x = split * size.width
        return ZStack(alignment: .leading) {
            Image(nsImage: after.image).resizable()
            Image(nsImage: before.image).resizable()
                .mask(alignment: .leading) { Rectangle().frame(width: x) }
            Rectangle().fill(FlightDeck.accent).frame(width: 2).offset(x: x - 1)
            Image(systemName: "arrow.left.and.right")
                .foregroundStyle(FlightDeck.background)
                .frame(width: 32, height: 32)
                .background(FlightDeck.accent, in: Circle()).offset(x: x - 16)
        }
        .frame(width: size.width, height: size.height)
        .contentShape(Rectangle())
        .gesture(DragGesture(minimumDistance: 0).onChanged {
            split = min(1, max(0, $0.location.x / max(1, size.width)))
        })
        .focusable()
        .onKeyPress(.leftArrow) { split = max(0, split - 0.05); return .handled }
        .onKeyPress(.rightArrow) { split = min(1, split + 0.05); return .handled }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Comparison divider")
        .accessibilityValue("\(Int((split * 100).rounded())) percent before")
        .accessibilityAdjustableAction { direction in
            split = min(1, max(0, split + (direction == .increment ? 0.05 : -0.05)))
        }
    }
}
