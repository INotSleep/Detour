import SwiftUI

struct Snippet: Decodable, Identifiable, Hashable {
    let id: String
    let name: String
    let command: String
    let tags: [String]?
    /// The AI agent that last made or changed it, until a person changes it or says to run it.
    var byAgent: AgentMark?

    struct AgentMark: Decodable, Hashable {
        let agent: String
    }
}

/// A snippet an agent changed, before the person first runs it: who changed it (nil when no agent
/// did, or the person already said yes), and the yes itself.
enum SnippetMark {
    static func agent(_ s: Snippet, vault: String) async -> String? {
        guard s.byAgent != nil else { return nil }
        let mark = try? await Core.shared.call("snippet_mark", ["vaultId": vault, "id": s.id]) as? [String: Any]
        return mark?["agent"] as? String
    }

    static func seen(_ s: Snippet, vault: String) async {
        _ = try? await Core.shared.call("snippet_ack", ["vaultId": vault, "id": s.id])
    }
}

/// What a snippet an agent changed runs, and the person's yes before it does.
struct AgentSnippetAsk: Identifiable {
    let snippet: Snippet
    let vault: String
    let agent: String
    var id: String { snippet.id }
}

extension View {
    /// Asks before running a snippet an agent changed: its command, Run or Cancel.
    func agentSnippetAlert(_ ask: Binding<AgentSnippetAsk?>, run: @escaping (AgentSnippetAsk) -> Void) -> some View {
        alert(
            ask.wrappedValue.map { String(localized: "\($0.agent) changed this snippet") } ?? "",
            isPresented: Binding(get: { ask.wrappedValue != nil }, set: { if !$0 { ask.wrappedValue = nil } }),
            presenting: ask.wrappedValue
        ) { a in
            Button("Cancel", role: .cancel) {}
            Button("Run") {
                Task {
                    await SnippetMark.seen(a.snippet, vault: a.vault)
                    run(a)
                }
            }
        } message: { a in
            Text(a.snippet.command).monospaced()
        }
    }
}

/// Snippets of one vault: the personal one (no name) or a team's.
struct SnippetGroup: Identifiable {
    let id: String
    let name: String?
    let snippets: [Snippet]

    func matching(_ hostTags: Set<String>) -> SnippetGroup? {
        let matches = snippets.filter { snippet in
            guard let tags = snippet.tags, !tags.isEmpty else { return true }
            return tags.contains { hostTags.contains(HostTags.key($0)) }
        }
        return matches.isEmpty ? nil : SnippetGroup(id: id, name: name, snippets: matches)
    }
}

struct SnippetTags: View {
    let snippet: Snippet

    var body: some View {
        if let tags = snippet.tags, !tags.isEmpty {
            Label(tags.joined(separator: ", "), systemImage: "tag")
                .font(.caption).foregroundStyle(.secondary).lineLimit(1)
        }
    }
}

/// Snippets of the vault and its teams. With a session, a tap runs one in it; without one, a tap
/// opens it (to change, for the personal vault's; to read and copy, for a team's). Deleting
/// one can be undone for a few seconds.
struct SnippetsView: View {
    /// Where a tap runs a snippet; nil only manages them.
    var session: TerminalSession?
    @Environment(\.dismiss) private var dismiss
    @EnvironmentObject private var app: AppModel
    private var groups: [SnippetGroup] { session?.snippetGroups ?? app.snippetGroups }
    private var teams: [SnippetGroup] { groups.filter { $0.id != VaultData.personal } }

    private struct TeamSnippet: Identifiable {
        let team: String
        let snippet: Snippet
        var id: String { snippet.id }
    }
    @State private var editing: Snippet?
    /// A team's snippet, shown to read and copy.
    @State private var viewing: Snippet?
    /// A team's snippet whose versions are shown.
    @State private var historyOf: TeamSnippet?
    @State private var adding = false
    @State private var error: String?
    /// A snippet an agent changed, waiting for the person's yes before it runs.
    @State private var asking: AgentSnippetAsk?
    /// A snippet just deleted, for Undo.
    @State private var deleted: (name: String, item: PersonalVault.JSON)?
    @State private var deletedAt = Date.distantPast

    var body: some View {
        NavigationStack {
            List {
                if let mine = groups.first(where: { $0.id == VaultData.personal })?.snippets {
                    Section {
                        ForEach(mine) { s in
                            row(s, vault: VaultData.personal, open: { editing = s })
                                .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                                    Button(role: .destructive) { Task { await delete(s) } } label: { Label("Delete", systemImage: "trash") }
                                        .tint(.red)
                                    Button { editing = s } label: { Label("Edit", systemImage: "pencil") }.tint(.accentColor)
                                }
                                .contextMenu {
                                    Button { editing = s } label: { Label("Edit", systemImage: "pencil") }
                                    Button { UIPasteboard.general.string = s.command; Haptics.success() } label: { Label("Copy", systemImage: "doc.on.doc") }
                                    Button(role: .destructive) { Task { await delete(s) } } label: { Label("Delete", systemImage: "trash") }
                                }
                        }
                    } header: {
                        if !teams.isEmpty { Text("My snippets") }
                    }
                }
                ForEach(teams) { t in
                    Section(t.name ?? "") {
                        ForEach(t.snippets) { s in
                            row(s, vault: t.id, open: { viewing = s }).contextMenu {
                                Button { UIPasteboard.general.string = s.command; Haptics.success() } label: { Label("Copy", systemImage: "doc.on.doc") }
                                Button { historyOf = TeamSnippet(team: t.id, snippet: s) } label: { Label("History", systemImage: "clock.arrow.circlepath") }
                            }
                        }
                    }
                }
                if let error {
                    Text(error).foregroundStyle(.red).font(.footnote)
                }
            }
            .overlay {
                if groups.isEmpty {
                    ContentUnavailableView {
                        Label("No snippets", systemImage: "chevron.left.forwardslash.chevron.right")
                    } actions: {
                        Button("New snippet") { adding = true }.buttonStyle(.borderedProminent)
                    }
                }
            }
            .navigationTitle("Snippets")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if session != nil {
                    ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } }
                }
                ToolbarItem(placement: .primaryAction) {
                    Button { adding = true } label: { Image(systemName: "plus") }
                        .accessibilityLabel("New snippet")
                }
            }
            .sheet(isPresented: $adding) { SnippetEditor(snippet: nil, saved: { await app.reload() }) }
            .sheet(item: $editing) { s in SnippetEditor(snippet: s, saved: { await app.reload() }) }
            .sheet(item: $viewing) { s in SnippetViewer(snippet: s) }
            .sheet(item: $historyOf, onDismiss: { Task { await app.reload() } }) { h in RecordHistoryView(vault: h.team, record: h.snippet.id, name: h.snippet.name) }
            .safeAreaInset(edge: .bottom) { undoBar }
            .agentSnippetAlert($asking) { a in
                session?.run(a.snippet, vault: a.vault)
                dismiss()
            }
            #if DEBUG
            .onAppear { if Shots.at("snippet-new") { adding = true } }
            #endif
            .refreshable { await app.reload() }
        }
    }

    private func row(_ s: Snippet, vault: String, open: @escaping () -> Void) -> some View {
        Button {
            guard let session else { return open() }
            Task {
                if let agent = await SnippetMark.agent(s, vault: vault) {
                    asking = AgentSnippetAsk(snippet: s, vault: vault, agent: agent)
                } else {
                    session.run(s, vault: vault)
                    dismiss()
                }
            }
        } label: {
            VStack(alignment: .leading, spacing: 3) {
                Text(s.name).font(.body.weight(.medium)).foregroundStyle(.primary)
                Text(s.command).font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(2)
                SnippetTags(snippet: s)
                if let by = s.byAgent {
                    Label(String(localized: "Changed by \(by.agent)"), systemImage: "cpu").font(.caption2).foregroundStyle(.secondary)
                }
            }
        }
        // A row, not a link: iOS 26 tints a list's buttons with the accent colour.
        .tint(.primary)
    }

    @ViewBuilder private var undoBar: some View {
        if let d = deleted {
            HStack {
                Text("Deleted \(d.name)").lineLimit(1)
                Spacer()
                Button("Undo") { Task { await undo() } }.bold()
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 14))
            .padding()
            .transition(.move(edge: .bottom).combined(with: .opacity))
        }
    }

    private func undo() async {
        guard let d = deleted else { return }
        withAnimation { deleted = nil }
        do {
            try await PersonalVault.edit { v in v["snippets"] = (v["snippets"] as? [PersonalVault.JSON] ?? []) + [d.item] }
            await app.reload()
        } catch {
            self.error = AppModel.describe(error)
        }
    }

    private func delete(_ s: Snippet) async {
        do {
            var removed: PersonalVault.JSON?
            try await PersonalVault.edit { v in
                var list = v["snippets"] as? [PersonalVault.JSON] ?? []
                if let i = list.firstIndex(where: { $0["id"] as? String == s.id }) {
                    removed = list.remove(at: i)
                    v["snippets"] = list
                }
            }
            if let removed {
                withAnimation { deleted = (s.name, removed) }
                let at = Date()
                deletedAt = at
                Task {
                    try? await Task.sleep(for: .seconds(5))
                    if deletedAt == at { withAnimation { deleted = nil } }
                }
            }
            error = nil
        } catch let f as CoreFailure {
            error = f["message"] ?? f.kind
        } catch {
            self.error = error.localizedDescription
        }
        await app.reload()
    }
}

private struct SnippetEditor: View {
    let snippet: Snippet?
    let saved: () async -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var command = ""
    @State private var tagText = ""
    @State private var busy = false
    @State private var error: String?

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("Name", text: $name)
                }
                Section {
                    TextEditor(text: $command)
                        .font(.body.monospaced())
                        .frame(minHeight: 120)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                } header: {
                    Text("Command")
                }
                Section("Host tags (match any)") {
                    HostTagField(placeholder: "All hosts", text: $tagText)
                }
                if let error { Text(error).foregroundStyle(.red).font(.footnote) }
            }
            .navigationTitle(snippet == nil ? "New snippet" : "Edit snippet")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    if busy { ProgressView() } else {
                        Button("Save") { Task { await save() } }
                            .disabled(name.trimmingCharacters(in: .whitespaces).isEmpty || command.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                }
            }
            .onAppear {
                if let snippet, name.isEmpty, command.isEmpty {
                    name = snippet.name
                    command = snippet.command
                    tagText = snippet.tags?.joined(separator: ", ") ?? ""
                }
            }
        }
    }

    private func save() async {
        busy = true
        let id = snippet?.id ?? PersonalVault.newId()
        do {
            try await PersonalVault.edit { v in
                var list = v["snippets"] as? [PersonalVault.JSON] ?? []
                let index = list.firstIndex { $0["id"] as? String == id }
                // A tag-only change keeps the agent mark until the command is confirmed.
                var item = index.map { list[$0] } ?? ["id": id]
                item["name"] = name.trimmingCharacters(in: .whitespaces)
                item["command"] = command
                item["tags"] = HostTags.parse(tagText)
                if let index { list[index] = item } else { list.append(item) }
                v["snippets"] = list
            }
            await saved()
            dismiss()
        } catch let f as CoreFailure {
            error = f["message"] ?? f.kind
        } catch {
            self.error = error.localizedDescription
        }
        busy = false
    }
}

/// A team's snippet: read it, copy it.
private struct SnippetViewer: View {
    let snippet: Snippet
    @Environment(\.dismiss) private var dismiss
    @State private var copies = 0

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Text(snippet.command).font(.body.monospaced()).textSelection(.enabled)
                    SnippetTags(snippet: snippet)
                }
                Section {
                    Button {
                        UIPasteboard.general.string = snippet.command
                        Haptics.success()
                        copies += 1
                    } label: {
                        Label(copies > 0 ? String(localized: "Copied") : String(localized: "Copy"), systemImage: copies > 0 ? "checkmark" : "doc.on.doc")
                    }
                    .sensoryFeedback(.success, trigger: copies)
                }
            }
            .navigationTitle(snippet.name)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
        .presentationDetents([.medium, .large])
    }
}
