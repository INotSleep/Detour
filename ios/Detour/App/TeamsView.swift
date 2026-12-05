import SwiftUI

/// This person's teams on this phone, their Detour ID for an admin to add, and joining one.
struct TeamsView: View {
    @EnvironmentObject var app: AppModel
    @State private var teams: [TeamEntry] = []
    @State private var me: MyId?
    @State private var joining = false
    @State private var copies = 0
    @State private var folderTeam: PendingTeam?
    /// A team opened by the screenshots.
    @State private var shown: TeamEntry.TeamView?

    var body: some View {
        List {
            if let me {
                Section {
                    Button {
                        UIPasteboard.general.string = me.detourId
                        Haptics.success()
                        copies += 1
                    } label: {
                        HStack {
                            Text(me.detourId).font(.footnote.monospaced()).foregroundStyle(.primary).lineLimit(2).truncationMode(.middle)
                            Spacer()
                            Image(systemName: copies > 0 ? "checkmark" : "doc.on.doc").foregroundStyle(copies > 0 ? Color.green : Color.accentColor)
                        }
                    }
                    .sensoryFeedback(.success, trigger: copies)
                    LabeledContent("Fingerprint", value: me.fingerprint).font(.footnote.monospaced())
                    ShareLink(item: me.detourId) { Label("Send", systemImage: "square.and.arrow.up") }
                } header: {
                    Text("My Detour ID")
                }
            }
            if !teams.isEmpty || !app.folderTeams.isEmpty {
                Section("Teams") {
                    ForEach(teams, id: \.id) { t in
                        if let v = t.view {
                            NavigationLink { TeamDetailView(team: v, reload: load) } label: { TeamRow(team: v) }
                        } else {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(t.path).lineLimit(1).truncationMode(.middle)
                                if let e = t.error { Text(Self.describe(e)).font(.footnote).foregroundStyle(.red) }
                            }
                        }
                    }
                    ForEach(app.folderTeams) { t in
                        FolderTeamRow(team: t) { folderTeam = t }
                    }
                }
            }
        }
        .navigationTitle("Teams")
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button { joining = true } label: { Image(systemName: "plus") }
                    .accessibilityLabel("Join a team")
            }
        }
        .overlay {
            if teams.isEmpty && app.folderTeams.isEmpty && me != nil {
                ContentUnavailableView {
                    Label("No teams", systemImage: "person.3")
                } actions: {
                    Button("Join a team") { joining = true }.buttonStyle(.borderedProminent)
                }
                .padding(.top, 220)
            }
        }
        .refreshable {
            await app.syncNow()
            await load()
        }
        .task {
            await load()
            #if DEBUG
            if Shots.at("team", "team-history", "team-rollback"), shown == nil {
                shown = teams.compactMap(\.view).first { $0.name == Shots.teamName }
            }
            #endif
        }
        .navigationDestination(isPresented: Binding(get: { shown != nil }, set: { if !$0 { shown = nil } })) {
            if let shown { TeamDetailView(team: shown, reload: load) }
        }
        .onChange(of: app.teamsVersion) { Task { await load() } }
        // A team joined by itself (from another device's link, a drive signed in to) shows too.
        .onChange(of: app.vaults.map(\.id)) { Task { await load() } }
        .onChange(of: app.tab) { if app.tab == .teams { Task { await load() } } }
        .sheet(isPresented: $joining, onDismiss: { Task { await load() } }) { JoinTeamView() }
        .sheet(item: $folderTeam, onDismiss: { Task { await load() } }) { t in TeamFromDriveView(team: t) }
    }

    /// Why a team could not be opened, as the core says it (JSON of its error).
    static func describe(_ error: String) -> String {
        guard let data = error.data(using: .utf8), let e = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return error }
        if e["kind"] as? String == "unavailable" { return String(localized: "Folder not found") }
        return e["message"] as? String ?? e["kind"] as? String ?? error
    }

    private func load() async {
        me = try? await Core.shared.call("my_id", as: MyId.self)
        teams = (try? await Core.shared.call("teams_list", as: [TeamEntry].self)) ?? []
    }
}

private struct TeamRow: View {
    let team: TeamEntry.TeamView

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(team.name).font(.body.weight(.medium))
            if team.joined {
                Text("\(team.people) members · \(team.data.hosts.count) hosts").font(.footnote).foregroundStyle(.secondary)
            } else {
                Text("Waiting for an admin to add your Detour ID").font(.footnote).foregroundStyle(.orange)
            }
        }
    }
}

/// A team: where it is kept, how syncing it goes, its members, removing it from the devices.
struct TeamDetailView: View {
    let team: TeamEntry.TeamView
    let reload: () async -> Void
    @EnvironmentObject var app: AppModel
    @Environment(\.dismiss) private var dismiss
    @State private var current: TeamEntry.TeamView?
    @State private var syncing = false
    @State private var confirmRemove = false
    /// The repository's server key now, to replace the one kept.
    @State private var replaceKey: String?
    @State private var error: String?
    /// The history, opened by the screenshots.
    @State private var history = false

    private var t: TeamEntry.TeamView { current ?? team }

    var body: some View {
        List {
            if let r = t.remote {
                Section {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(r.url).font(.callout.monospaced()).lineLimit(2).truncationMode(.middle)
                        Text(status(r)).font(.footnote).foregroundStyle(r.error != nil ? Color.red : r.pending ? Color.orange : Color.secondary)
                    }
                    if r.error?.kind == "driveSignIn", let p = r.error?.drive {
                        DriveSignInAgainRow(need: DriveSignInNeed(provider: p, account: r.error?.account)) { Task { await sync() } }
                    } else if r.error?.kind == "hostKeyUnknown", let fp = r.error?.fingerprint {
                        Text(fp).font(.footnote.monospaced()).foregroundStyle(.secondary)
                        syncButton("Trust and connect") { await sync(trust: fp) }
                    } else if r.error?.kind == "hostKeyChanged", let actual = r.error?.actual {
                        Button("Replace server key") { replaceKey = actual }.disabled(syncing)
                    } else {
                        syncButton("Sync now") { await sync() }
                    }
                }
            }
            if !t.joined {
                Section { Text("Waiting for an admin to add your Detour ID").foregroundStyle(.orange) }
            }
            Section("Members") {
                // The recovery key last, named in this person's language.
                ForEach(t.members.filter { !$0.isRecovery } + t.members.filter(\.isRecovery), id: \.id) { m in
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(m.isRecovery ? String(localized: "Recovery key") : m.isYou ? String(localized: "\(m.name) (you)") : m.name)
                            Text(m.fingerprint).font(.caption.monospaced()).foregroundStyle(.secondary)
                        }
                        Spacer()
                        Text(roleName(m.role)).font(.footnote).foregroundStyle(.secondary)
                    }
                }
            }
            if t.joined {
                Section {
                    NavigationLink { TeamHistoryView(vault: t.id) } label: { Label("History", systemImage: "clock.arrow.circlepath") }
                }
            }
            Section {
                Button(role: .destructive) { confirmRemove = true } label: { Label("Remove from all devices", systemImage: "trash") }
            }
            if let error {
                Text(error).foregroundStyle(.red).font(.footnote)
            }
        }
        .navigationTitle(t.name)
        .navigationDestination(isPresented: $history) { TeamHistoryView(vault: t.id) }
        #if DEBUG
        .task { if Shots.at("team-history", "team-rollback") { history = true } }
        #endif
        .refreshable { await sync() }
        .confirmationDialog("Replace the server key?", isPresented: Binding(get: { replaceKey != nil }, set: { if !$0 { replaceKey = nil } }), titleVisibility: .visible, presenting: replaceKey) { fp in
            Button("Replace key", role: .destructive) { Task { await replaceServerKey(fp) } }
        } message: { fp in
            Text(fp)
        }
        .confirmationDialog("Remove \"\(t.name)\" from all your devices?", isPresented: $confirmRemove, titleVisibility: .visible) {
            Button("Remove", role: .destructive) { Task { await remove() } }
        } message: {
            Text("The team vault and your membership stay, you can reconnect anytime.")
        }
    }

    private func status(_ r: TeamEntry.Remote) -> String {
        if let e = r.error { return syncErrorText(e) }
        if syncing { return String(localized: "Syncing…") }
        if r.pending { return String(localized: "Not sent yet") }
        guard let at = r.syncedAt else { return String(localized: "Not synced yet") }
        let ago = RelativeDateTimeFormatter().localizedString(for: Date(timeIntervalSince1970: at / 1000), relativeTo: Date())
        return String(localized: "Synced \(ago)")
    }

    private func roleName(_ role: String) -> String {
        switch role {
        case "owner": String(localized: "Owner")
        case "admin": String(localized: "Admin")
        default: String(localized: "Member")
        }
    }

    /// A button that syncs, with a spinner while it goes.
    private func syncButton(_ title: LocalizedStringKey, action: @escaping () async -> Void) -> some View {
        Button { Task { await action() } } label: {
            HStack {
                Text(title)
                if syncing {
                    Spacer()
                    ProgressView()
                }
            }
        }
        .disabled(syncing)
    }

    /// `trust`: the repository's new server key, which the person agreed to.
    private func sync(trust: String? = nil) async {
        await syncWith { try await Core.shared.call("team_sync", ["id": t.id, "trustFingerprint": trust], as: TeamEntry.TeamView.self) }
    }

    private func replaceServerKey(_ fingerprint: String) async {
        await syncWith { try await Core.shared.call("team_replace_server_key", ["id": t.id, "fingerprint": fingerprint], as: TeamEntry.TeamView.self) }
    }

    /// A call that syncs the team and gives it back.
    private func syncWith(_ call: () async throws -> TeamEntry.TeamView) async {
        syncing = true
        error = nil
        do {
            current = try await call()
        } catch {
            self.error = coreErrorText(error)
        }
        syncing = false
        await app.reload()
        await reload()
    }

    private func remove() async {
        do {
            _ = try await Core.shared.call("team_leave", ["id": t.id])
            await app.reload()
            await reload()
            dismiss()
        } catch {
            self.error = coreErrorText(error)
        }
    }
}

/// Joining a team an admin added this person to: its repository or drive folder, the creator's
/// fingerprint to compare, then joined.
struct JoinTeamView: View {
    @EnvironmentObject var app: AppModel
    @Environment(\.dismiss) private var dismiss
    @StateObject private var storage = StorageModel()
    @State private var found: Found?
    @State private var me: MyId?
    @State private var busy = false
    @State private var error: String?
    /// The repository's server is new: its key, to trust before going on.
    @State private var newServerKey: String?
    @State private var trusted: String?

    struct Found {
        let root: String
        let rootFingerprint: String
        let clone: String
    }

    private struct Inspected: Decodable {
        let info: Info
        let clone: String
        struct Info: Decodable {
            let root: String
            let rootFingerprint: String
        }
    }

    var body: some View {
        NavigationStack {
            Form {
                StorageSections(model: storage)
                if let found {
                    Section {
                        LabeledContent("Vault creator", value: found.rootFingerprint).font(.callout.monospaced())
                        if let me { LabeledContent("Your fingerprint", value: me.fingerprint).font(.footnote.monospaced()) }
                    } footer: {
                        Text("Compare the fingerprint with the team's creator")
                    }
                }
                if let error {
                    Text(error).foregroundStyle(.red).font(.footnote)
                }
            }
            .navigationTitle("Join team")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    if busy {
                        ProgressView()
                    } else {
                        Button(found == nil ? String(localized: "Next") : String(localized: "Trust and join")) { Task { await submit() } }.disabled(!storage.ready)
                    }
                }
            }
            .onChange(of: storage.kind) { found = nil; error = nil }
            .onChange(of: storage.url) { found = nil; trusted = nil }
            .newServerKeyAlert($newServerKey) { fp in Task { await submit(trust: fp) } }
            .onChange(of: storage.folder) { found = nil }
            .task { me = try? await Core.shared.call("my_id", as: MyId.self) }
        }
    }

    private func submit(trust: String? = nil) async {
        if let trust { trusted = trust }
        busy = true
        error = nil
        defer { busy = false }
        do {
            if let found {
                if storage.kind == .drive {
                    _ = try await Core.shared.call("team_join_drive", ["clone": found.clone, "root": found.root, "drive": storage.drive])
                } else {
                    var p = storage.git
                    p["clone"] = found.clone
                    p["root"] = found.root
                    _ = try await Core.shared.call("team_join_git", p)
                }
                await app.reload()
                dismiss()
            } else {
                var git = storage.git
                if let trusted { git["trustFingerprint"] = trusted }
                let r: Inspected = storage.kind == .drive
                    ? try await Core.shared.call("team_inspect_drive", ["drive": storage.drive], as: Inspected.self)
                    : try await Core.shared.call("team_inspect_git", git, as: Inspected.self)
                found = Found(root: r.info.root, rootFingerprint: r.info.rootFingerprint, clone: r.clone)
            }
        } catch let f as CoreFailure where f.kind == "hostKeyUnknown" && f["fingerprint"] != nil {
            newServerKey = f["fingerprint"]
        } catch {
            self.error = coreErrorText(error, folder: storage.kind == .drive)
        }
    }
}
