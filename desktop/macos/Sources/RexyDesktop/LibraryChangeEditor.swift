import SwiftUI

struct LibraryChangeEditor: View {
    @Environment(\.dismiss) private var dismiss
    @State var change: LibraryChange
    let children: Int
    let apply: (LibraryChange) -> Void
    @FocusState private var focused: Bool
    @State private var newBase = KnowledgeCollection(name: "")

    private var action: LibraryChange.Action { change.action }
    private var destructive: Bool { action == .delete || action == .remove }
    private var verb: String {
        switch action {
        case .edit: "Edit"
        case .rename: "Rename"
        case .create, .child: "Create"
        case .duplicate: "Duplicate"
        case .save: "Save"
        case .add: change.linked.isEmpty ? "Add" : "Save and add"
        case .move: "Move"
        case .remove: "Remove"
        case .delete: "Delete permanently"
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(action.rawValue).font(FlightDeck.TypeScale.title)
            if change.needsTitle {
                TextField(action == .rename ? "Name" : "Note title", text: $change.title).focused($focused)
                if !change.title.isEmpty && !change.validTitle {
                    Text("Use a title of 1–100 characters.").foregroundStyle(FlightDeck.warning)
                }
                if action == .child, let parent = change.items.first {
                    Label(parent.name, systemImage: "arrow.turn.down.right").lineLimit(2)
                }
                if action == .duplicate {
                    Text("Copy the text and page properties into a separate note. Subpages stay with the original.")
                }
            } else {
                let names = change.items.prefix(3).map(\.name).joined(separator: ", ")
                if change.items.count > 1 { Text("\(change.items.count) selected") }
                Text(verbatim: names + (change.items.count > 3 ? " and \(change.items.count - 3) more" : ""))
                    .lineLimit(3).font(FlightDeck.TypeScale.heading)
            }
            if change.needsBase || change.createsNote {
                Picker("Save in", selection: $change.destination) {
                    if !change.needsBase { Text("Library only").tag(UUID?.none) }
                    else { Text("Choose a base").tag(UUID?.none) }
                    Text("New knowledge base…").tag(Optional(newBase.id))
                    ForEach(change.groups) { group in
                        if !change.needsBase || group.id != change.source?.id {
                            Text(verbatim: group.name).tag(Optional(group.id))
                        }
                    }
                }.disabled(action == .child)
                if change.destination == newBase.id {
                    TextField("Knowledge base name", text: $newBase.name)
                    if !validName && !newBase.name.isEmpty {
                        Text("Use a unique name of up to 64 characters.").foregroundStyle(FlightDeck.warning)
                    }
                }
            }
            explanation.foregroundStyle(FlightDeck.muted)
            if children > 0 && (destructive || action == .move) {
                Label("\(children) subpage\(children == 1 ? "" : "s") will stay behind without a parent\(action == .delete ? "." : " in this base.")",
                      systemImage: "exclamationmark.triangle").foregroundStyle(FlightDeck.warning)
            }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                if destructive {
                    Button(verb, role: .destructive) { submit() }
                } else {
                    Button(verb) { submit() }.keyboardShortcut(.defaultAction)
                        .disabled((change.needsBase && change.destination == nil) ||
                                  (change.destination == newBase.id && !validName) ||
                                  (change.needsTitle && !change.validTitle))
                }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(22).frame(width: 420)
        .onAppear { focused = change.needsTitle }
    }

    @ViewBuilder private var explanation: some View {
        switch action {
        case .rename:
            Text("Renaming changes this item everywhere it appears in Library. Original files and messages stay unchanged.")
        case .remove:
            Text("Remove from “\(change.source?.name ?? "")” only. The saved content stays in Library and any other bases.")
        case .delete:
            if change.items.contains(where: \.isNote) {
                Text("This permanently deletes the selected Library content, including authored pages. You cannot undo this.")
            } else {
                Text("Permanently delete the saved copies from this Mac. Original files and conversations stay unchanged.")
                if change.items.contains(where: { $0.sourceKind == .chat }) {
                    Text("Available chat items can still appear as links.")
                }
            }
            if !change.affectedBases.isEmpty {
                let affected = "Also removed from " + change.affectedBases.joined(separator: ", ")
                ViewThatFits(in: .vertical) {
                    Text(verbatim: affected).fixedSize(horizontal: false, vertical: true)
                    ScrollView { Text(verbatim: affected) }
                }.frame(maxHeight: 96, alignment: .leading)
            }
        case .move:
            Text("Move from “\(change.source?.name ?? "")”. Other memberships stay unchanged.")
        case .save, .add:
            if !change.linked.isEmpty {
                Text(change.linked.count == 1 ? "Save a local copy. The original message stays unchanged." :
                    "Save local copies of \(change.linked.count) linked items. Original messages stay unchanged.")
            }
            if action == .add { Text("Existing notes stay shared. Edits appear in every base that uses them.") }
        default:
            Text("Saved on this Mac without a project. You can edit the note immediately.")
        }
    }

    private var validName: Bool {
        let name = newBase.name.trimmingCharacters(in: .whitespacesAndNewlines)
        return !name.isEmpty && name.count <= 64 && !change.groups.contains { $0.name.lowercased() == name.lowercased() }
    }

    private func submit() {
        if change.destination == newBase.id {
            newBase.name = newBase.name.trimmingCharacters(in: .whitespacesAndNewlines)
            change.newBase = newBase
        }
        dismiss()
        apply(change)
    }
}

extension LibraryChange.Action {
    static func choices(for item: LibraryItem, inBase: Bool) -> [Self] {
        if item.saved == nil { return [.save, .add] }
        var actions: [Self] = item.kind == .image ? [.rename] : [.rename, .duplicate]
        actions += inBase ? [.add, .move, .remove] : [.add]
        return actions + [.delete]
    }
}
