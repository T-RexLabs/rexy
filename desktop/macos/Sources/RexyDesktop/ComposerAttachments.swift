import RexyClient
import SwiftUI

/// Keep the draft in view, even after a large drop. Numbers always refer to
/// the full list, including items available through the review.
enum AttachmentSlot: Hashable {
    // The grid must refresh both when a pin moves and when another takes its place.
    case item(Int, UUID)
    case more(Range<Int>, UUID)

    static func visible(_ pins: [Annotation]) -> [Self] {
        func item(_ index: Int) -> Self { .item(index, pins[index].id) }
        if pins.count <= 4 { return pins.indices.map(item) }
        let last = pins.count - 1
        return [item(0), item(1), .more(2..<last, pins[2].id), item(last)]
    }
}

struct ComposerAttachments: View {
    @EnvironmentObject private var model: DesktopModel

    var body: some View {
        let pins = model.annotations
        let pending = model.editingWebNote ? nil : model.pendingWebSelection
        let others = model.otherWebMoves
        if model.hasUnresolvedFiles || model.hasMessageContext || pending != nil || !others.isEmpty {
            content(pins: pins, pending: pending, others: others)
        }
    }

    private func content(pins: [Annotation], pending: Annotation?, others: [Annotation]) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if model.fileImport != nil {
                HStack { ProgressView().controlSize(.small); Text("Reading files…") }
            } else if let first = model.tabs.pendingFiles.first {
                Button { model.openChatFiles(first.id.uuidString) } label: {
                    Label("Review files (\(model.tabs.pendingFiles.count)) before sending", systemImage: "exclamationmark.circle")
                        .foregroundStyle(FlightDeck.warning)
                }.buttonStyle(ControlStyle())
            }
            if let pending {
                Button { model.attach(pending) } label: {
                    Label("Attach \(model.attachmentTitle(pending))", systemImage: "plus")
                        .lineLimit(1).truncationMode(.middle)
                        .padding(.horizontal, 8).padding(.vertical, 6)
                        .overlay(RoundedRectangle(cornerRadius: FlightDeck.Radius.compact)
                            .strokeBorder(FlightDeck.accent.opacity(0.6), style: StrokeStyle(dash: [4, 3])))
                }
                .help(pending.selection?.replacementText == nil
                      ? "Attach this selection without a note. Page text stays local."
                      : "Attach the proposed text without the original label.")
            }
            if !others.isEmpty {
                Button {
                    for move in others { model.attach(move) }
                } label: {
                    Label(others.count == 1 ? "Attach other change" : "Attach \(others.count) other changes",
                          systemImage: "plus")
                }
                .help(others.map(\.text).joined(separator: "\n"))
            }

            if model.hasMessageContext {
                HStack {
                    Button(action: review) {
                        HStack(spacing: 5) {
                            Text(pins.isEmpty ? "Preview message" : "Context · \(pins.count)")
                            Image(systemName: "chevron.right").font(FlightDeck.TypeScale.caption)
                        }
                    }
                    .help("Review message text and attachments")
                    .disabled(!DesktopCommand.reviewContext.info(model).enabled)
                    Spacer(minLength: 0)
                    if model.showsComposerProposal {
                        if let issue = model.proposalIssue {
                            Text(issue).lineLimit(1).foregroundStyle(FlightDeck.muted)
                                .help(issue).accessibilityLabel(issue)
                        } else {
                            Button(model.proposalAction) { model.requestProposal() }
                                .buttonStyle(.plain)
                                .disabled(model.busy)
                        }
                    }
                }
            }
            if !pins.isEmpty {
                // Reserve room for both sides of a text change and the two actions.
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 264), spacing: 6)], spacing: 5) {
                    ForEach(AttachmentSlot.visible(pins), id: \.self) { slot in
                        switch slot {
                        case .item(let index, _):
                            chip(pins[index], number: index + 1)
                        case .more(let hidden, let first):
                            Button {
                                review()
                                model.review.attachmentFocus = first
                            } label: {
                                Text("+\(hidden.count) more")
                                    .frame(maxWidth: .infinity, minHeight: 28)
                                    .contentShape(Rectangle())
                            }
                            .accessibilityLabel("Review all \(pins.count) attachments, \(hidden.count) more")
                            .disabled(!DesktopCommand.reviewContext.info(model).enabled)
                        }
                    }
                }
            }
        }
        .font(FlightDeck.TypeScale.secondary)
        .foregroundStyle(FlightDeck.accent)
    }

    private func review() {
        model.runCommand(.reviewContext)
    }

    private func chip(_ pin: Annotation, number: Int) -> some View {
        let saved = model.isSavedSelection(pin)
        let title = model.attachmentTitle(pin)
        let action = saved && pin.selection?.unit == .css ? "Reselect on page" : pin.contextType
        let label = "\(number) · " + (saved ? "Saved · " : "") + title

        let note = pin.note.isEmpty ? "" : "\n" + pin.note
        let hint = "\(action) · \(title)\(note)"
        return HStack(spacing: 0) {
            Button {
                if pin.isDocumentCard { model.openChatFiles(pin.id.uuidString) }
                else { model.reveal(pin) }
            } label: {
                attachmentLabel(pin, title: title, number: number, saved: saved)
            }
            .accessibilityLabel("\(action) · \(label)")
            .help(hint)

            Button { model.editNote(pin) } label: { Image(systemName: "pencil") }
                .buttonStyle(ControlStyle())
                .accessibilityLabel("Edit annotation \(label)").help("Edit note")
            Button { model.remove(pin) } label: { Image(systemName: "xmark") }
                .buttonStyle(ControlStyle())
                .accessibilityLabel("Remove attachment \(label)").help("Remove from draft")
        }
        .foregroundStyle(FlightDeck.muted)
        .padding(.leading, 8).padding(.trailing, 2)
        .background(FlightDeck.accent.opacity(0.06), in: RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
        .overlay(RoundedRectangle(cornerRadius: FlightDeck.Radius.compact)
            .strokeBorder(FlightDeck.accent.opacity(0.4)).allowsHitTesting(false))
        .onHover { model.review.highlightedNote = $0 ? pin.id : nil }
        .onDisappear { if model.review.highlightedNote == pin.id { model.review.highlightedNote = nil } }
    }

    private func attachmentLabel(_ pin: Annotation, title: String, number: Int, saved: Bool) -> some View {
        HStack(spacing: 5) {
            if model.annotations.count > 1 {
                Text("\(number)").monospacedDigit().fixedSize().foregroundStyle(FlightDeck.accent)
            }
            if pin.isDocumentCard {
                DocumentCard(pin: pin, title: title)
            } else {
                Image(systemName: saved ? "clock" : pin.contextIcon)
                if let replacement = pin.selection?.replacementText {
                    Text(verbatim: pin.selection?.localLabel ?? pin.targetTitle)
                    Image(systemName: "arrow.right").font(FlightDeck.TypeScale.caption)
                    Text(verbatim: replacement).foregroundStyle(FlightDeck.working)
                } else {
                    Text(verbatim: title).truncationMode(pin.file == nil ? .tail : .middle)
                }
            }
        }
        .foregroundStyle(FlightDeck.text)
        .lineLimit(1)
        .frame(maxWidth: .infinity, minHeight: 28, alignment: .leading)
        .contentShape(Rectangle())
    }
}

private extension Annotation {
    var isDocumentCard: Bool { image != nil || context.hasPrefix("Attached file: ") }
}

private struct DocumentCard: View {
    let pin: Annotation
    let title: String
    @State private var thumbnail: NSImage?

    var body: some View {
        HStack(spacing: 8) {
            if let thumbnail {
                Image(nsImage: thumbnail).resizable().scaledToFill().frame(width: 32, height: 32)
                    .clipShape(RoundedRectangle(cornerRadius: FlightDeck.Radius.compact))
            } else {
                Image(systemName: pin.contextIcon).font(FlightDeck.TypeScale.heading)
                    .frame(width: 28, height: 32).foregroundStyle(FlightDeck.accent)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: title).truncationMode(.middle)
                Text(pin.image == nil ? "Text · Preview" : "Image · Preview")
                    .font(FlightDeck.TypeScale.caption).foregroundStyle(FlightDeck.muted)
            }
        }
        .padding(.vertical, 6)
        .task(id: pin.id) { thumbnail = pin.previewImage }
    }
}
