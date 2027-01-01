import SwiftUI
import UniformTypeIdentifiers

/// The hosts of one vault: the personal one or a team's (chips at the top switch, and new hosts go
/// to the one shown), in its groups or, in a team, this person's own. A tap connects; a hold opens
/// the menu, and moving the finger then drags the host to another place or group of the vault.
struct HostsView: View {
    @EnvironmentObject var app: AppModel
    @State private var query = ""
    /// Draws the list again from the data, after a row that isn't a host was moved.
    @State private var listVersion = 0
    @State private var joining = false
    /// The host editor: a host's id, or "" for a new one.
    @State private var editing: EditTarget?
    /// What was just deleted, for Undo.
    @State private var deleted: Deleted?
    @State private var deletedAt = Date.distantPast
    @State private var ownLogin: Host?
    /// A team host whose versions are shown.
    @State private var historyOf: Host?
    @State private var folderTeam: PendingTeam?
    /// A group being named: a new one (`from` nil) or one renamed.
    @State private var naming: Naming?
    /// A group whose settings are open.
    @State private var settingsOf: ListedGroup?
    @State private var newName = ""
    /// Why the last change failed, shown for a moment.
    @State private var failure: String?
    /// The vault chip a dragged host is over: hosts don't go there.
    @State private var overVault: String?

    private struct EditTarget: Identifiable { let id: String }
    /// `parent`: the group it is in.
    private struct Naming { let from: ListedGroup?; var parent = "" }

    private enum Deleted {
        case host(vault: String, json: VaultData.JSON, label: String)
        /// `moved`: into another group, not deleted.
        case sharedGroup(vault: String, undo: Groups.Undo, name: String, moved: Bool = false)
        case mineGroup(vault: String, layout: [MyGroup], name: String, moved: Bool = false)

        var label: String {
            switch self {
            case .host(_, _, let l), .mineGroup(_, _, let l, _), .sharedGroup(_, _, let l, _): l
            }
        }

        var moved: Bool {
            switch self {
            case .host: false
            case .mineGroup(_, _, _, let m), .sharedGroup(_, _, _, let m): m
            }
        }
    }

    /// A row of the hosts list: a group's header, one of its hosts, or what an empty group shows.
    /// The groups are rows of one list (not sections), so that a host dragged moves into another
    /// group as well (SwiftUI moves rows within one ForEach only).
    private enum Row: Identifiable {
        case header(ListedGroup, title: String)
        case host(Host, ListedGroup, first: Bool, last: Bool)
        case empty(ListedGroup)
        /// A place to drop a host at a group's top or end, too thin to take hold of: the list
        /// takes no row in the place of one that can't move (a header, the hint).
        case slot(ListedGroup, end: Bool)

        var id: String {
            switch self {
            case .header(let g, _): "head-\(g.key)"
            case .host(let h, _, _, _): h.id
            case .empty(let g): "empty-\(g.key)"
            case .slot(let g, let end): "slot-\(end ? "end" : "top")-\(g.key)"
            }
        }

        var group: ListedGroup {
            switch self {
            case .header(let g, _), .host(_, let g, _, _), .empty(let g), .slot(let g, _): g
            }
        }
    }

    private static func rows(_ groups: [ListedGroup], named: Bool) -> [Row] {
        var out: [Row] = []
        for g in groups {
            if let title = g.name.isEmpty ? (named ? String(localized: "No group") : nil) : g.label {
                out.append(.header(g, title: title))
            }
            out.append(.slot(g, end: false))
            // What a group with groups inside holds is under it: no hint there, only a place to drop a host.
            if g.hosts.isEmpty, !g.inner { out.append(.empty(g)) }
            for (i, h) in g.hosts.enumerated() {
                out.append(.host(h, g, first: i == 0, last: i == g.hosts.count - 1))
            }
            out.append(.slot(g, end: true))
        }
        return out
    }

    private static let dragPrefix = "detour-host:"

    private var vault: VaultHosts? { app.vaults.first { $0.id == app.hostsVault } ?? app.vaults.first }
    private var mine: Bool {
        guard let v = vault, v.team, v.layout != nil else { return false }
        return app.mineViews.contains(v.id)
    }
    /// Everyone arranges their own grouping; the shared one is for those who manage it.
    private var canArrange: Bool { vault.map { mine || $0.canManage } ?? false }
    private var q: String { query.trimmingCharacters(in: .whitespaces).lowercased() }

    private var groups: [ListedGroup] {
        guard let v = vault else { return [] }
        let hosts = q.isEmpty ? v.hosts : v.hosts.filter { "\($0.label) \($0.address) \($0.login) \($0.group)".lowercased().contains(q) }
        if mine, let layout = v.layout { return Groups.tree(Groups.listMine(hosts, layout, v.groups, withEmpty: q.isEmpty && canArrange)) }
        return Groups.tree(Groups.list(hosts, v.groups, withEmpty: q.isEmpty && canArrange))
    }

    private var noneKey: String { mine ? Groups.mineNone : Groups.sharedKey("") }

    private func canDrag(_ h: Host) -> Bool { canArrange && (mine || h.editable) && q.isEmpty }

    var body: some View {
        let groups = self.groups
        let named = groups.contains { !$0.name.isEmpty }
        NavigationStack {
            List {
                if app.vaults.count > 1, let v = vault {
                    Section { picker(v) }
                }
                if query.isEmpty, !app.driveSignIns.isEmpty || !app.folderTeams.isEmpty {
                    Section {
                        ForEach(app.driveSignIns) { need in
                            DriveSignInAgainRow(need: need) { Task { await app.driveSignedIn() } }
                        }
                        ForEach(app.folderTeams) { t in
                            FolderTeamRow(team: t) { folderTeam = t }
                        }
                    }
                }
                let rows = Self.rows(groups, named: named)
                if !rows.isEmpty {
                    Section {
                        ForEach(rows) { row in rowView(row, groups: groups) }
                            .onMove { from, to in moveRows(rows, from: from, to: to, groups: groups) }
                            .id(listVersion)
                    }
                }
            }
            // The drop slots are a point high; every other row is taller by its content.
            .environment(\.defaultMinListRowHeight, 1)
            .animation(.default, value: app.hostsVault)
            .overlay { empty(groups) }
            .safeAreaInset(edge: .bottom) { bottomBars }
            .searchable(text: $query)
            .refreshable { await app.syncNow() }
            .navigationTitle("Hosts")
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    if canArrange {
                        Menu {
                            Button { editing = EditTarget(id: "") } label: { Label("New host", systemImage: "server.rack") }
                            Button { newName = ""; naming = Naming(from: nil) } label: { Label("New group", systemImage: "folder.badge.plus") }
                        } label: { Image(systemName: "plus") }
                            .accessibilityLabel("New host")
                    } else {
                        Button { editing = EditTarget(id: "") } label: { Image(systemName: "plus") }
                            .accessibilityLabel("New host")
                    }
                }
            }
            .alert(naming?.from == nil ? Text("New group") : Text("Rename"), isPresented: Binding(get: { naming != nil }, set: { if !$0 { naming = nil } })) {
                TextField("Name", text: $newName)
                Button { commitName() } label: { naming?.from == nil ? Text("Create") : Text("Save") }
                Button("Cancel", role: .cancel) { naming = nil }
            }
            .sheet(isPresented: $joining) { SyncJoinView() }
            .sheet(item: $editing) { t in HostEditor(hostId: t.id.isEmpty ? nil : t.id, vault: vault?.id ?? VaultData.personal, saved: { await app.reload() }) }
            .sheet(item: $ownLogin) { h in OwnLoginEditor(host: h, saved: { await app.reload() }) }
            .sheet(item: $historyOf) { h in RecordHistoryView(vault: h.vaultId, record: h.id, name: h.label) }
            .sheet(item: $folderTeam) { t in TeamFromDriveView(team: t) }
            .sheet(item: $settingsOf) { g in
                if let v = vault { GroupSettingsView(vault: v, group: g) }
            }
            .task { await shot() }
            .onAppear { joinIfLinked() }
            .onChange(of: app.pendingJoin) { joinIfLinked() }
        }
    }

    /// The vaults as chips, and for a team, its groups or this person's own. A host dragged onto
    /// another vault's chip doesn't go there: the chip locks and says so.
    @ViewBuilder private func picker(_ current: VaultHosts) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(app.vaults) { v in
                    let selected = v.id == current.id
                    Button {
                        Haptics.select()
                        withAnimation { app.showVault(v.id) }
                    } label: {
                        HStack(spacing: 5) {
                            if overVault == v.id { Image(systemName: "lock.fill").font(.caption) }
                            Text(v.name ?? String(localized: "Personal")).lineLimit(1)
                        }
                        .font(.subheadline.weight(selected ? .semibold : .medium))
                        .foregroundStyle(selected ? Color.white : Color.primary)
                        .padding(.horizontal, 14)
                        .padding(.vertical, 7)
                        .background(selected ? Color.accentColor : Color(.tertiarySystemFill), in: Capsule())
                        .opacity(overVault == v.id ? 0.5 : 1)
                    }
                    .buttonStyle(.plain)
                    .dropDestination(for: String.self) { _, _ in
                        overVault = nil
                        return false
                    } isTargeted: { over in
                        guard !selected else { return }
                        withAnimation(.easeOut(duration: 0.15)) {
                            if over { overVault = v.id } else if overVault == v.id { overVault = nil }
                        }
                    }
                }
            }
            .padding(.horizontal, 20)
        }
        .listRowInsets(EdgeInsets(top: 4, leading: 0, bottom: 4, trailing: 0))
        .listRowBackground(Color.clear)
        if current.team {
            Picker("", selection: Binding(get: { app.mineViews.contains(current.id) }, set: { on in
                Task { if let e = await app.setMineView(current, on) { fail(e) } }
            })) {
                Text("Shared groups").tag(false)
                Text("My groups").tag(true)
            }
            .pickerStyle(.segmented)
            .listRowInsets(EdgeInsets(top: 4, leading: 20, bottom: 8, trailing: 20))
            .listRowBackground(Color.clear)
        }
    }

    /// A row of the list, drawn as the sections were: headers on the background, a group's hosts
    /// on a card of their own.
    @ViewBuilder private func rowView(_ row: Row, groups: [ListedGroup]) -> some View {
        switch row {
        case .header(let g, let title):
            header(g, title: title, groups: groups)
                .font(.footnote)
                .foregroundStyle(.secondary)
                .padding(.top, g.depth > 0 ? 10 : 18)
                .listRowInsets(EdgeInsets(top: 0, leading: 20 + Self.indent(g), bottom: 6, trailing: 8))
                .listRowBackground(Color.clear)
                .listRowSeparator(.hidden)
                .moveDisabled(true)
        case .slot:
            Color.clear
                .frame(height: 1)
                .listRowInsets(EdgeInsets())
                .listRowBackground(Color.clear)
                .listRowSeparator(.hidden)
        case .host(let h, let g, let first, let last):
            hostRow(h, in: g, groups: groups)
                .padding(.leading, Self.indent(g))
                .listRowBackground(Self.card(first: first, last: last).padding(.leading, Self.indent(g)))
                .listRowSeparator(.hidden, edges: Self.edges(first: first, last: last))
                .moveDisabled(!canDrag(h))
        case .empty(let g):
            // Movable, or the list cancels a host let go over it (a row that can't move takes
            // no drop); its hold is taken first, so the hint itself is never lifted.
            Text("Drag hosts here")
                .foregroundStyle(.secondary)
                .padding(.leading, Self.indent(g))
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
                .highPriorityGesture(LongPressGesture(minimumDuration: 0.15).onEnded { _ in })
                .listRowBackground(Self.card(first: true, last: true).padding(.leading, Self.indent(g)))
                .listRowSeparator(.hidden)
        }
    }

    /// How far a group inside others stands from the edge.
    private static func indent(_ g: ListedGroup) -> CGFloat { CGFloat(min(g.depth, 4)) * 16 }

    /// A group's card behind its row: rounded at the group's first and last host.
    private static func card(first: Bool, last: Bool) -> some View {
        UnevenRoundedRectangle(topLeadingRadius: first ? 10 : 0, bottomLeadingRadius: last ? 10 : 0, bottomTrailingRadius: last ? 10 : 0, topTrailingRadius: first ? 10 : 0)
            .fill(Color(.secondarySystemGroupedBackground))
    }

    /// No line above a group's first host or under its last.
    private static func edges(first: Bool, last: Bool) -> VerticalEdge.Set {
        var e: VerticalEdge.Set = []
        if first { e.insert(.top) }
        if last { e.insert(.bottom) }
        return e
    }

    /// A group's header: its menu behind "…" (and a hold), for a named group.
    @ViewBuilder private func header(_ g: ListedGroup, title: String, groups: [ListedGroup]) -> some View {
        if g.name.isEmpty {
            Text(title).textCase(.uppercase)
        } else {
            HStack {
                Text(title).textCase(.uppercase)
                Spacer()
                Menu { groupMenu(g, groups: groups) } label: {
                    Image(systemName: "ellipsis")
                        .font(.body)
                        .frame(width: 32, height: 22)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel("Settings")
            }
            .contextMenu { groupMenu(g, groups: groups) }
        }
    }

    /// A group's settings (this person's login and proxy for its hosts), and for those who may
    /// arrange it, renaming and deleting it.
    @ViewBuilder private func groupMenu(_ g: ListedGroup, groups: [ListedGroup]) -> some View {
        // In a section's header, whose capitals the menu would take too.
        Group {
            Button { openSettings(g) } label: { Label("Settings", systemImage: "slider.horizontal.3") }
            if canArrange {
                Button { newName = ""; naming = Naming(from: nil, parent: g.name) } label: { Label("New group inside", systemImage: "folder.badge.plus") }
                Button { newName = g.label; naming = Naming(from: g, parent: Groups.parent(g.name)) } label: { Label("Rename", systemImage: "pencil") }
                // While searching not all groups are there to tell where it can go.
                let names = groups.map(\.name).filter { !$0.isEmpty }
                let targets = q.isEmpty ? ([""] + names).filter { $0 != Groups.parent(g.name) && Groups.canMove(names, g.name, into: $0) } : []
                if !targets.isEmpty {
                    Menu {
                        ForEach(targets, id: \.self) { to in
                            Button(to.isEmpty ? String(localized: "Top level") : to) { Task { await moveGroup(g, into: to) } }
                        }
                    } label: { Label("Move to group", systemImage: "folder") }
                }
                Button(role: .destructive) { Task { await deleteGroup(g) } } label: { Label("Delete", systemImage: "trash") }
            }
        }
        .textCase(nil)
    }

    @ViewBuilder private func hostRow(_ host: Host, in g: ListedGroup, groups: [ListedGroup]) -> some View {
        let row = Button { app.open(host) } label: { HostRow(host: host) }
            .tint(.primary)
            .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                if host.editable {
                    Button(role: .destructive) { Task { await delete(host) } } label: { Label("Delete", systemImage: "trash") }
                        .tint(.red)
                    Button { editing = EditTarget(id: host.id) } label: { Label("Edit", systemImage: "pencil") }
                        .tint(.accentColor)
                }
            }
            .contextMenu {
                Button { app.open(host) } label: { Label("Connect", systemImage: "terminal") }
                Button { app.openFiles(host) } label: { Label("Files", systemImage: "folder") }
                Button { UIPasteboard.general.string = sshCommand(host); Haptics.success() } label: { Label("Copy ssh command", systemImage: "doc.on.doc") }
                if host.vaultId != VaultData.personal {
                    Button { ownLogin = host } label: { Label("My login", systemImage: "person.badge.key") }
                    Button { historyOf = host } label: { Label("History", systemImage: "clock.arrow.circlepath") }
                }
                if canDrag(host) {
                    // Also without dragging: into another group, last.
                    let targets = groups.filter { $0.key != g.key && !$0.name.isEmpty }
                    Menu {
                        ForEach(targets) { t in
                            Button(t.name) { move(host.id, to: t.key, name: t.name, before: nil, groups: groups) }
                        }
                        if !g.name.isEmpty {
                            Button("No group") { move(host.id, to: noneKey, name: "", before: nil, groups: groups) }
                        }
                    } label: { Label("Move to group", systemImage: "folder") }
                }
                if host.editable {
                    Button { editing = EditTarget(id: host.id) } label: { Label("Edit", systemImage: "pencil") }
                    Button(role: .destructive) { Task { await delete(host) } } label: { Label("Delete", systemImage: "trash") }
                }
            }
        if canDrag(host) {
            row.onDrag { NSItemProvider(object: (Self.dragPrefix + host.id) as NSString) }
        } else {
            row
        }
    }

    /// A host dragged to another place of the list: into the group of the row above where it
    /// lands (a header, a host, an empty group's hint), before the host under it in that group.
    /// Only hosts move.
    private func moveRows(_ rows: [Row], from: IndexSet, to: Int, groups: [ListedGroup]) {
        #if DEBUG
        Shots.log("onMove from \(Array(from)) to \(to) rows " + rows.enumerated().map { i, r in
            switch r {
            case .header(let g, _): "\(i):H[\(g.name)]"
            case .host(let h, _, _, _): "\(i):\(h.label)"
            case .empty(let g): "\(i):E[\(g.name)]"
            case .slot(let g, let end): "\(i):S\(end ? "end" : "top")[\(g.name)]"
            }
        }.joined(separator: " "))
        #endif
        guard let i = from.first, case .host(let h, let fromGroup, _, _) = rows[i] else {
            // The list moved it on screen already: back where it is.
            listVersion += 1
            return
        }
        var rest = rows
        rest.remove(at: i)
        let at = to > i ? to - 1 : to
        guard let g = (at > 0 ? rest[at - 1] : rest.first)?.group else { return }
        var before: String?
        if at == 0 {
            before = g.hosts.first { $0.id != h.id }?.id
        } else if at < rest.count, case .host(let next, let ng, _, _) = rest[at], ng.key == g.key {
            before = next.id
        } else if at < rest.count, case .slot(let sg, end: false) = rest[at], sg.key == g.key {
            // Just under the header, over the group's top slot: first in it.
            before = g.hosts.first { $0.id != h.id }?.id
        }
        #if DEBUG
        Shots.log("  -> group \(g.key) before \(before ?? "-")")
        #endif
        // Back where it was: no move.
        if g.key == fromGroup.key {
            let ids = fromGroup.hosts.map(\.id)
            if let k = ids.firstIndex(of: h.id), (k + 1 < ids.count ? ids[k + 1] : nil) == before { return }
        }
        move(h.id, to: g.key, name: g.name, before: before, groups: groups)
    }

    /// Puts a host of the vault shown into a group, before `before` (or last): shown at once, saved behind.
    private func move(_ id: String, to key: String, name: String, before: String?, groups: [ListedGroup]) {
        guard var v = vault, let h = v.hosts.first(where: { $0.id == id }), canDrag(h) else { return }
        Haptics.select()
        if mine, let layout = v.layout {
            // A group of mine that only a path names gets to be one first.
            let real = groups.first { $0.key == key && $0.implied }.map { Groups.mineReal(layout, $0.name) }
            let next = Groups.mineMoveHost(real?.layout ?? layout, groups, host: id, to: real.map { Groups.mineKey($0.group.id) } ?? key, before: before)
            v.layout = next
            Task {
                do { try await app.showWhileSaving(v) { try await Groups.saveLayout(v.id, next) } } catch { fail(AppModel.describe(error)) }
                await app.reload()
            }
        } else {
            let changes = Groups.moved(v.hosts, host: id, to: name, before: before)
            v.hosts = Groups.applied(v.hosts, changes)
            Task {
                do { try await app.showWhileSaving(v) { try await Groups.moveHosts(v.id, changes) } } catch { fail(AppModel.describe(error)) }
                await app.reload()
            }
        }
    }

    private func fail(_ message: String) {
        Haptics.warning()
        withAnimation { failure = message }
        Task {
            try? await Task.sleep(for: .seconds(4))
            if failure == message { withAnimation { failure = nil } }
        }
    }

    private func commitName() {
        guard let n = naming, let v = vault else { return }
        naming = nil
        let own = Groups.clean(newName)
        let name = Groups.joined(n.parent, own)
        guard !own.isEmpty, name != n.from?.name else { return }
        // Renamed, it takes the groups inside it along: they must not end up among those of another.
        let names = groups.map(\.name).filter { !$0.isEmpty }
        let taken = n.from.map { f in Groups.exists(names.filter { !Groups.within($0, f.name) }, name) } ?? names.contains { $0.lowercased() == name.lowercased() }
        guard !taken else { return fail(String(localized: "There is already a group with this name")) }
        Task {
            do {
                if mine, let layout = v.layout {
                    if let f = n.from { try await Groups.saveLayout(v.id, Groups.mineRename(layout, from: f.name, to: name)) }
                    else { try await Groups.saveLayout(v.id, Groups.mineAdd(layout, name)) }
                } else if let from = n.from {
                    try await Groups.renameGroup(v.id, from: from.name, to: name)
                } else {
                    try await Groups.addGroup(v.id, name)
                }
            } catch {
                fail(AppModel.describe(error))
            }
            await app.reload()
        }
    }

    /// Screenshots (debug builds): opens the screen asked for.
    private func shot() async {
        #if DEBUG
        guard let screen = Shots.screen else { return }
        var local: Host?
        for _ in 0..<40 {
            local = app.sections.flatMap(\.hosts).first { $0.label == Shots.localLabel }
            if local != nil { break }
            try? await Task.sleep(for: .milliseconds(250))
        }
        guard let local else { return }
        func named(_ label: String, team: Bool = false) -> Host? {
            app.vaults.first { $0.team == team && (!team || $0.name == Shots.teamName) }?.hosts.first { $0.label == label }
        }
        switch screen {
        case "host-new": editing = EditTarget(id: "")
        case "host-edit": editing = named("web-1").map { EditTarget(id: $0.id) }
        case "host-cert": editing = named("db-primary").map { EditTarget(id: $0.id) }
        case "host-route": editing = named("web-2").map { EditTarget(id: $0.id) }
        case "group-settings":
            if let v = app.vaults.first(where: { !$0.team }) { settingsOf = Groups.list(v.hosts, v.groups, withEmpty: false).first { $0.name == "Production" } }
        case "team-hosts", "team-record", "team-restore":
            for _ in 0..<40 where Shots.team(app) == nil { try? await Task.sleep(for: .milliseconds(250)) }
            guard let team = Shots.team(app) else { return }
            app.showVault(team.id)
            if screen != "team-hosts" {
                try? await Task.sleep(for: .seconds(1))
                historyOf = named("api-1", team: true)
            }
        case "terminal":
            app.open(local)
            for _ in 0..<60 {
                if app.terminals.first?.state == .connected { break }
                try? await Task.sleep(for: .milliseconds(250))
            }
            try? await Task.sleep(for: .seconds(1))
            app.terminals.first?.run(Shots.terminalCommands)
            // The terminal whole, without the keyboard.
            try? await Task.sleep(for: .seconds(2))
            app.terminals.first?.toggleKeyboard(shown: true)
        // What a server with a second step asks, as the core says it: over the terminal while it comes up.
        case "login-code", "login-wait":
            app.open(local)
            var step: [String: Any] = ["id": 1, "label": "web-1", "user": "deploy", "address": "10.0.1.11", "text": "", "again": true, "prompts": [["text": "Verification code:", "echo": false]]]
            LoginSteps.shared.event("login.step", step)
            if screen == "login-wait" {
                try? await Task.sleep(for: .seconds(3))
                step["prompts"] = [[String: Any]]()
                step["again"] = false
                LoginSteps.shared.event("login.step", step)
            }
        // Groups inside groups, made as a person makes them.
        case "groups":
            guard let v = app.vaults.first(where: { !$0.team }) else { return }
            _ = try? await Groups.moveGroup(v.id, "Staging", into: "Production")
            try? await Groups.addGroup(v.id, "Lab / Firewalls / External")
            await app.reload()
        case "files": app.openFiles(local)
        case "snippets", "snippet-new": app.tab = .snippets
        case "keys", "key", "key-soon", "key-future", "key-expired", "key-addcert", "key-import", "key-new": app.tab = .keys
        case "proxies", "proxy-add": app.tab = .proxies
        case "teams", "team", "team-history", "team-rollback": app.tab = .teams
        case "settings", "settings-theme", "settings-keyboard", "sync", "sync-setup", "sync-connect": app.tab = .settings
        case "keyskb", "editor":
            app.open(local)
            for _ in 0..<60 {
                if app.terminals.first?.state == .connected { break }
                try? await Task.sleep(for: .milliseconds(250))
            }
            try? await Task.sleep(for: .seconds(1))
            app.terminals.first?.run("clear\nls -la app logs")
            app.terminals.first?.showKeysKeyboard(true)
            if screen == "editor" {
                try? await Task.sleep(for: .seconds(1))
                app.terminals.first?.customizing = true
            }
        case "history", "historyzsh":
            // As a person does it: open the host and go straight to the shell's history (no
            // keyboard swaps, which send the size anyway). A command that wraps at the phone's
            // width but not at 80 columns, then a short one, then the arrows.
            app.open(local)
            for _ in 0..<60 {
                if app.terminals.first?.state == .connected { break }
                try? await Task.sleep(for: .milliseconds(100))
            }
            let t = app.terminals.first
            if screen == "history" {
                t?.run("exec /bin/bash --norc")
                try? await Task.sleep(for: .milliseconds(500))
                t?.run("PS1='deploy@build-mac:~$ '")
            }
            try? await Task.sleep(for: .milliseconds(500))
            t?.run("stty size")
            try? await Task.sleep(for: .milliseconds(500))
            t?.run("echo a-command-that-wraps-at-55-not-at-80")
            try? await Task.sleep(for: .milliseconds(500))
            t?.run("ls")
            try? await Task.sleep(for: .milliseconds(500))
            for key in ["up", "up", "down", "up", "up"] {
                t?.input(KeyCodes.bytes(key, appCursor: t?.appCursor ?? false) ?? [])
                try? await Task.sleep(for: .milliseconds(400))
            }
            Shots.dump(t, "history arrows")
        case "sessions":
            app.open(local)
            app.openFiles(local)
            try? await Task.sleep(for: .seconds(3))
            app.showTerminals = false
            app.tab = .sessions
        default: break
        }
        #endif
    }

    private func delete(_ host: Host) async {
        do {
            guard let removed = try await VaultData.remove(host: host.id, in: host.vaultId) else { return }
            await app.reload()
            showDeleted(.host(vault: host.vaultId, json: removed, label: host.label))
        } catch {
            fail(AppModel.describe(error))
        }
    }

    private func deleteGroup(_ g: ListedGroup) async {
        guard let v = vault else { return }
        do {
            if mine, let layout = v.layout {
                try await Groups.saveLayout(v.id, Groups.mineRemove(layout, g.name))
                showDeleted(.mineGroup(vault: v.id, layout: layout, name: g.label))
            } else {
                let undo = try await Groups.removeGroup(v.id, g.name)
                showDeleted(.sharedGroup(vault: v.id, undo: undo, name: g.label))
            }
        } catch {
            fail(AppModel.describe(error))
        }
        await app.reload()
    }

    /// Puts a group, with those inside it, into another one ("": to the top).
    private func moveGroup(_ g: ListedGroup, into parent: String) async {
        guard let v = vault else { return }
        do {
            if mine, let layout = v.layout {
                try await Groups.saveLayout(v.id, Groups.mineMove(layout, g.name, into: parent))
                showDeleted(.mineGroup(vault: v.id, layout: layout, name: g.label, moved: true))
            } else {
                let undo = try await Groups.moveGroup(v.id, g.name, into: parent)
                showDeleted(.sharedGroup(vault: v.id, undo: undo, name: g.label, moved: true))
            }
        } catch {
            fail(AppModel.describe(error))
        }
        await app.reload()
    }

    /// A group of mine that only a path names gets to be one first: its settings are kept by its id.
    private func openSettings(_ g: ListedGroup) {
        guard mine, g.implied, let v = vault, let layout = v.layout else { settingsOf = g; return }
        let real = Groups.mineReal(layout, g.name)
        Task {
            do {
                try await Groups.saveLayout(v.id, real.layout)
                await app.reload()
                settingsOf = ListedGroup(key: Groups.mineKey(real.group.id), name: g.name, mine: real.group, hosts: [])
            } catch {
                fail(AppModel.describe(error))
            }
        }
    }

    private func showDeleted(_ d: Deleted) {
        withAnimation { deleted = d }
        let at = Date()
        deletedAt = at
        Task {
            try? await Task.sleep(for: .seconds(5))
            if deletedAt == at { withAnimation { deleted = nil } }
        }
    }

    private func undo() async {
        guard let d = deleted else { return }
        withAnimation { deleted = nil }
        do {
            switch d {
            case .host(let vault, let json, _): try await VaultData.save(host: json, in: vault)
            case .sharedGroup(let vault, let undo, _, _): try await Groups.undo(vault, undo)
            case .mineGroup(let vault, let layout, _, _): try await Groups.saveLayout(vault, layout)
            }
        } catch {
            fail(AppModel.describe(error))
        }
        await app.reload()
    }

    @ViewBuilder private var bottomBars: some View {
        VStack(spacing: 0) {
            if overVault != nil {
                bar { Label("Can't move hosts between vaults", systemImage: "lock.fill").foregroundStyle(.primary) }
            }
            if let failure {
                bar { Label(failure, systemImage: "exclamationmark.circle").foregroundStyle(.red).lineLimit(3) }
            }
            if let d = deleted {
                bar {
                    (d.moved ? Text("Moved \(d.label)") : Text("Deleted \(d.label)")).lineLimit(1)
                    Spacer()
                    Button("Undo") { Task { await undo() } }.bold()
                }
            }
        }
    }

    private func bar(@ViewBuilder _ content: () -> some View) -> some View {
        HStack { content() }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 14))
            .padding(.horizontal)
            .padding(.bottom, 8)
            .transition(.move(edge: .bottom).combined(with: .opacity))
    }

    private func sshCommand(_ h: Host) -> String {
        "ssh " + (h.port == 22 ? "" : "-p \(h.port) ") + "\(h.login)@\(h.address)"
    }

    /// A join link opened the app: the form, filled in from it.
    private func joinIfLinked() {
        guard app.pendingJoin != nil else { return }
        if app.sync?.enabled == true { app.pendingJoin = nil } else { joining = true }
    }

    @ViewBuilder private func empty(_ groups: [ListedGroup]) -> some View {
        if (vault?.hosts.isEmpty ?? true) && app.driveSignIns.isEmpty && app.folderTeams.isEmpty {
            ContentUnavailableView {
                Label("No hosts", systemImage: "server.rack")
            } actions: {
                if app.sync?.enabled != true && vault?.team != true {
                    Button("Connect to your vault") { joining = true }.buttonStyle(.borderedProminent)
                }
            }
        } else if !q.isEmpty && groups.isEmpty {
            ContentUnavailableView.search(text: query)
        }
    }
}

private struct HostRow: View {
    let host: Host

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(host.label).font(.body.weight(.medium)).foregroundStyle(.primary)
            Text("\(host.login)@\(host.address)\(host.port == 22 ? "" : ":\(host.port)")")
                .font(.caption.monospaced())
                .foregroundStyle(.secondary)
        }
        .padding(.vertical, 2)
    }
}
