import SwiftUI

struct Snippet: Decodable, Identifiable, Hashable {
    let id: String
    let name: String
    let command: String
    /// The AI agent that last made or changed it, until a person changes it or says to run it.
    var byAgent: AgentMark?
    /// The hosts it is for: those with one of these tags; none is for every host.
    var tags: [String]?

    func isFor(_ hostTags: [String]) -> Bool {
        guard let tags, !tags.isEmpty else { return true }
        return tags.contains { Tags.has(hostTags, $0) }
    }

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

private struct SnippetsData: Decodable {
    let snippets: [Snippet]
}

/// Snippets of one vault: the personal one (no name) or a team's.
struct SnippetGroup: Identifiable {
    let id: String
    let name: String?
    let snippets: [Snippet]

    /// Those for a host with these tags; nil when there are none.
    func forHost(_ tags: [String]) -> SnippetGroup? {
        let some = snippets.filter { $0.isFor(tags) }
        return some.isEmpty ? nil : SnippetGroup(id: id, name: name, snippets: some)
    }

    static func load() async -> [SnippetGroup] {
        let mine = (try? await Core.shared.call("vault_get", as: SnippetsData.self).snippets) ?? []
        let teams = (try? await Core.shared.call("teams_list", as: [TeamSnippets].self)) ?? []
        var out = mine.isEmpty ? [] : [SnippetGroup(id: "personal", name: nil, snippets: mine)]
        for t in teams {
            guard let v = t.view, !v.data.snippets.isEmpty else { continue }
            out.append(SnippetGroup(id: v.id, name: v.name, snippets: v.data.snippets))
        }
        return out
    }
}

private struct TeamSnippets: Decodable {
    let view: Team?

    struct Team: Decodable {
        let id: String
        let name: String
        let data: SnippetsData
    }
}

/// Snippets of the vault and its teams. With a session, those for its host (and on request the
/// others), and a tap runs one in it; without one, a tap opens it (to change, for the personal
/// vault's; to read and copy, for a team's). Deleting one can be undone for a few seconds.
struct SnippetsView: View {
    /// Where a tap runs a snippet; nil only manages them.
    var session: TerminalSession?
    @Environment(\.dismiss) private var dismiss
    @State private var mine: [Snippet]?
    @State private var teams: [TeamList] = []
    /// The tags of the session's host.
    @State private var hostTags: [String] = []
    /// In a session: those for other hosts too.
    @State private var all = false

    private struct TeamList: Identifiable {
        let id: String
        let name: String
        let snippets: [Snippet]
    }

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
    @State private var deleted: Snippet?
    @State private var deletedAt = Date.distantPast
    /// The same as the vault had it, with what this screen doesn't show.
    @State private var removed: PersonalVault.JSON?

    private func shown(_ list: [Snippet]) -> [Snippet] {
        session == nil || all ? list : list.filter { $0.isFor(hostTags) }
    }

    private var hides: Bool { ([mine ?? []] + teams.map(\.snippets)).contains { shown($0).count < $0.count } }

    var body: some View {
        NavigationStack {
            List {
                if let mine = mine.map(shown) {
                    Section {
                        ForEach(mine) { s in
                            row(s, vault: "personal", open: { editing = s })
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
                        if !teams.isEmpty && !mine.isEmpty { Text("My snippets") }
                    }
                }
                ForEach(teams.filter { !shown($0.snippets).isEmpty }) { t in
                    Section(t.name) {
                        ForEach(shown(t.snippets)) { s in
                            row(s, vault: t.id, open: { viewing = s }).contextMenu {
                                Button { UIPasteboard.general.string = s.command; Haptics.success() } label: { Label("Copy", systemImage: "doc.on.doc") }
                                Button { historyOf = TeamSnippet(team: t.id, snippet: s) } label: { Label("History", systemImage: "clock.arrow.circlepath") }
                            }
                        }
                    }
                }
                if hides {
                    Button("Show all snippets") { withAnimation { all = true } }
                }
                if let error {
                    Text(error).foregroundStyle(.red).font(.footnote)
                }
            }
            .overlay {
                if mine == nil {
                    ProgressView()
                } else if mine?.isEmpty == true && teams.isEmpty {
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
            .sheet(isPresented: $adding) { SnippetEditor(snippet: nil, saved: { await load() }) }
            .sheet(item: $editing) { s in SnippetEditor(snippet: s, saved: { await load() }) }
            .sheet(item: $viewing) { s in SnippetViewer(snippet: s) }
            .sheet(item: $historyOf, onDismiss: { Task { await load() } }) { h in RecordHistoryView(vault: h.team, record: h.snippet.id, name: h.snippet.name) }
            .safeAreaInset(edge: .bottom) { undoBar }
            .agentSnippetAlert($asking) { a in
                session?.run(a.snippet.command)
                dismiss()
            }
            .task {
                await load()
                #if DEBUG
                if Shots.at("snippet-new") { adding = true }
                #endif
            }
            .refreshable { await load() }
        }
    }

    private func row(_ s: Snippet, vault: String, open: @escaping () -> Void) -> some View {
        Button {
            guard let session else { return open() }
            Task {
                if let agent = await SnippetMark.agent(s, vault: vault) {
                    asking = AgentSnippetAsk(snippet: s, vault: vault, agent: agent)
                } else {
                    session.run(s.command)
                    dismiss()
                }
            }
        } label: {
            VStack(alignment: .leading, spacing: 3) {
                Text(s.name).font(.body.weight(.medium)).foregroundStyle(.primary)
                Text(s.command).font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(2)
                if let tags = s.tags, !tags.isEmpty {
                    Text(verbatim: tags.joined(separator: " · ")).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }
                if let by = s.byAgent {
                    Label(String(localized: "Changed by \(by.agent)"), systemImage: "cpu").font(.caption2).foregroundStyle(.secondary)
                }
            }
        }
        // A row, not a link: iOS 26 tints a list's buttons with the accent colour.
        .tint(.primary)
    }

    private func load() async {
        if let host = session?.host { hostTags = await Tags.now(host) }
        mine = (try? await Core.shared.call("vault_get", as: SnippetsData.self).snippets) ?? []
        let list = (try? await Core.shared.call("teams_list", as: [TeamSnippets].self)) ?? []
        teams = list.compactMap { t in
            guard let v = t.view, !v.data.snippets.isEmpty else { return nil }
            return TeamList(id: v.id, name: v.name, snippets: v.data.snippets)
        }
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
        let was = removed.flatMap { $0["id"] as? String == d.id ? $0 : nil }
        let item: PersonalVault.JSON = was ?? ["id": d.id, "name": d.name, "command": d.command, "tags": d.tags ?? []]
        try? await PersonalVault.edit { v in v["snippets"] = (v["snippets"] as? [PersonalVault.JSON] ?? []) + [item] }
        await load()
    }

    private func delete(_ s: Snippet) async {
        withAnimation { deleted = s }
        removed = nil
        let at = Date()
        deletedAt = at
        Task {
            try? await Task.sleep(for: .seconds(5))
            if deletedAt == at { withAnimation { deleted = nil } }
        }
        do {
            var was: PersonalVault.JSON?
            try await PersonalVault.edit { v in
                let list = v["snippets"] as? [PersonalVault.JSON] ?? []
                was = list.first { $0["id"] as? String == s.id }
                v["snippets"] = list.filter { $0["id"] as? String != s.id }
            }
            removed = was
            error = nil
        } catch let f as CoreFailure {
            error = f["message"] ?? f.kind
        } catch {
            self.error = error.localizedDescription
        }
        await load()
    }
}

private struct SnippetEditor: View {
    let snippet: Snippet?
    let saved: () async -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var command = ""
    @State private var tags = ""
    /// The tags the vault's hosts have: only those can match.
    @State private var known: [String] = []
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
                Section {
                    TagsField(placeholder: "Every host", text: $tags, known: known)
                } header: {
                    Text("Host tags")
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
                    tags = (snippet.tags ?? []).joined(separator: ", ")
                }
            }
            .task { known = Tags.known((try? await PersonalVault.get())?["hosts"]) }
        }
    }

    private func save() async {
        busy = true
        let item: PersonalVault.JSON = ["id": snippet?.id ?? PersonalVault.newId(), "name": name.trimmingCharacters(in: .whitespaces), "command": command, "tags": Tags.parse(tags)]
        do {
            try await PersonalVault.edit { v in
                var list = v["snippets"] as? [PersonalVault.JSON] ?? []
                if let i = list.firstIndex(where: { $0["id"] as? String == item["id"] as? String }) { list[i] = item } else { list.append(item) }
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
