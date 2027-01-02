import SwiftUI

// A team's history (`team_log`, `team_deleted`), one record's versions (`team_history`) and going
// back (`team_rollback_plan`, `team_rollback`), as the desktop's History tab and dialog show them.
// Android's TeamHistory.kt is the same screen.

/// One thing an entry of a team's logs changed (detour_core::team::history::ChangeView).
struct HistoryChange {
    let kind: String
    let coll: String?
    let record: String?
    let name: String
    /// Fields set and their new values.
    let fields: [String: Any]
    /// Secret fields set: named, never shown.
    let secrets: [String]
    let member: String?
    let level: String?
    /// Written but not accepted: it changed nothing, and its values are not given.
    let rejected: Bool

    init(_ m: [String: Any]) {
        kind = m["kind"] as? String ?? ""
        coll = m["coll"] as? String
        record = m["record"] as? String
        name = m["name"] as? String ?? ""
        fields = m["fields"] as? [String: Any] ?? [:]
        secrets = m["secrets"] as? [String] ?? []
        member = m["member"] as? String
        level = m["level"] as? String
        rejected = m["rejected"] as? Bool ?? false
    }
}

/// An entry of a team's logs (detour_core::team::history::LogEntryView).
struct HistoryEntry: Identifiable {
    let id: String
    let at: Double
    let authorName: String
    let isYou: Bool
    let device: String
    let thisDevice: Bool
    let changes: [HistoryChange]

    init(_ m: [String: Any]) {
        id = m["entry"] as? String ?? ""
        at = (m["at"] as? NSNumber)?.doubleValue ?? 0
        authorName = m["authorName"] as? String ?? ""
        isYou = m["isYou"] as? Bool ?? false
        device = m["device"] as? String ?? ""
        thisDevice = m["thisDevice"] as? Bool ?? false
        changes = (m["changes"] as? [[String: Any]] ?? []).map(HistoryChange.init)
    }

    /// Changes records in a way undoing it can take back.
    var undoable: Bool { changes.contains { $0.record != nil && $0.kind != "access" && !$0.rejected } }

    static func list(_ v: Any) -> [HistoryEntry] { (v as? [[String: Any]] ?? []).map(HistoryEntry.init) }
}

/// A record deleted now, with who deleted it and when.
struct DeletedRecord: Identifiable {
    let id: String
    let coll: String
    let name: String
    let at: Double
    let authorName: String
    let isYou: Bool

    init(_ m: [String: Any]) {
        id = m["record"] as? String ?? ""
        coll = m["coll"] as? String ?? ""
        name = m["name"] as? String ?? ""
        at = (m["at"] as? NSNumber)?.doubleValue ?? 0
        authorName = m["authorName"] as? String ?? ""
        isYou = m["isYou"] as? Bool ?? false
    }
}

/// One record going back, as `team_rollback_plan` says.
struct PlanItem: Identifiable {
    struct Field {
        let field: String
        let secret: Bool
        let from: Any?
        let to: Any?
    }

    let id: String
    let coll: String
    let name: String
    /// `restore`, `remove` or `change`.
    let action: String
    let fields: [Field]
    let allowed: Bool

    init(_ m: [String: Any]) {
        id = m["record"] as? String ?? ""
        coll = m["coll"] as? String ?? ""
        name = m["name"] as? String ?? ""
        action = m["action"] as? String ?? "change"
        fields = (m["fields"] as? [[String: Any]] ?? []).map { Field(field: $0["field"] as? String ?? "", secret: $0["secret"] as? Bool ?? false, from: $0["from"], to: $0["to"]) }
        allowed = m["allowed"] as? Bool ?? false
    }
}

/// What to go back to (detour_core::team::history::Rollback), and the title of what shows it.
struct RollbackTarget: Identifiable {
    let id = UUID()
    let to: [String: Any]
    let title: String
}

/// A team's changes in words, as the desktop says them.
enum HistoryText {
    /// Fields that are bookkeeping, or follow from another field shown, not something a person set.
    static let hidden: Set<String> = ["order", "forwardAgent", "createdAt", "publicKey", "hasPassphrase", "bits"]

    static func coll(_ c: String?) -> String {
        switch c {
        case "host": String(localized: "Host")
        case "key": String(localized: "Key")
        case "snippet": String(localized: "Snippet")
        case "tunnel": String(localized: "Tunnel")
        case "proxy": String(localized: "Proxy")
        case "group": String(localized: "Group")
        default: ""
        }
    }

    static func record(_ c: String?, _ name: String) -> String {
        let what = coll(c)
        return String(localized: "\(what) \"\(name)\"")
    }

    static func change(_ c: HistoryChange) -> String {
        let what = coll(c.coll)
        let name = c.name
        switch c.kind {
        case "created": return String(localized: "\(what) \"\(name)\" added")
        case "changed": return String(localized: "\(what) \"\(name)\" changed")
        case "deleted": return String(localized: "\(what) \"\(name)\" deleted")
        case "restored": return String(localized: "\(what) \"\(name)\" restored")
        case "teamCreated": return String(localized: "Team created")
        case "teamRenamed": return String(localized: "Team renamed to \"\(name)\"")
        case "memberAdded": return String(localized: "\(name) added to the team")
        case "memberChanged": return String(localized: "\(name): role changed")
        case "memberRemoved": return String(localized: "\(name) removed from the team")
        case "access":
            let member = c.member ?? ""
            switch c.level {
            case "view": return String(localized: "\(member): view · \"\(name)\"")
            case "secret": return String(localized: "\(member): secret · \"\(name)\"")
            case "edit": return String(localized: "\(member): edit · \"\(name)\"")
            default: return String(localized: "\(member): none · \"\(name)\"")
            }
        default: return name
        }
    }

    static func label(_ field: String) -> String {
        switch field {
        case "label", "name": String(localized: "Name")
        case "address": String(localized: "Address")
        case "port", "bindPort": String(localized: "Port")
        case "user": String(localized: "User")
        case "group": String(localized: "Group")
        case "tags": String(localized: "Tags")
        case "auth": String(localized: "Auth")
        case "password": String(localized: "Password")
        case "command": String(localized: "Command")
        case "target": String(localized: "Target")
        case "viaHostId", "jumpHostId": String(localized: "Via host")
        case "proxyId", "proxy": String(localized: "Proxy")
        case "oldAlgorithms": String(localized: "Old encryption")
        case "kind", "algorithm": String(localized: "Type")
        case "passphrase": String(localized: "Passphrase")
        case "fingerprint": String(localized: "Fingerprint")
        case "privateKey": String(localized: "Private key")
        default: field
        }
    }

    /// A field's value in words: a tunnel's host by its name, its type, a key's type.
    static func value(_ coll: String?, _ field: String, _ v: Any?, fields: [String: Any] = [:], hosts: [String: String]) -> String {
        if coll == "tunnel", field == "kind", let k = v as? String {
            switch k {
            case "local": return String(localized: "Open a server port here")
            case "remote": return String(localized: "Expose my port on the server")
            case "dynamic": return String(localized: "Proxy through the server")
            default: break
            }
        }
        if coll == "tunnel", field == "viaHostId", let id = v as? String { return hosts[id] ?? "?" }
        // A group's or a host's jump host by its name.
        if field == "jumpHostId", let id = v as? String { return hosts[id] ?? "?" }
        if field == "proxy", let o = v as? [String: Any], o["type"] as? String == "jump" { return (o["hostId"] as? String).flatMap { hosts[$0] } ?? "?" }
        // A host's login by the words its editor uses, not the stored type.
        if field == "auth", let o = v as? [String: Any] {
            switch o["type"] as? String {
            case "password": return String(localized: "Password")
            case "key": return String(localized: "Key")
            case "agent": return "ssh-agent"
            default: break
            }
        }
        if coll == "key", field == "algorithm", let a = v as? String {
            switch a {
            case "ed25519": return "Ed25519"
            case "ecdsa": return "ECDSA"
            case "rsa": return (fields["bits"] as? NSNumber).map { "RSA \($0.intValue)" } ?? "RSA"
            default: return a
            }
        }
        return show(v)
    }

    static func show(_ v: Any?) -> String {
        let empty = String(localized: "empty")
        guard let v, !(v is NSNull) else { return empty }
        switch v {
        case let s as String: return s.isEmpty ? empty : s
        case let a as [Any]: return a.isEmpty ? empty : a.map { show($0) }.joined(separator: ", ")
        case let o as [String: Any]:
            if let t = o["type"] { return "\(t)" }
            return (try? JSONSerialization.data(withJSONObject: o)).flatMap { String(data: $0, encoding: .utf8) } ?? ""
        case let n as NSNumber: return CFGetTypeID(n) == CFBooleanGetTypeID() ? (n.boolValue ? "true" : "false") : n.stringValue
        default: return "\(v)"
        }
    }

    private static func isEmpty(_ v: Any) -> Bool {
        switch v {
        case is NSNull: true
        case let s as String: s.isEmpty
        case let a as [Any]: a.isEmpty
        case let n as NSNumber: CFGetTypeID(n) == CFBooleanGetTypeID() && !n.boolValue
        default: false
        }
    }

    /// What a change set: "Address: 10.0.0.2 · Password: changed".
    static func fields(_ c: HistoryChange, hosts: [String: String]) -> String? {
        let shown = c.fields.filter { k, v in !hidden.contains(k) && !(c.kind == "created" && (k == "label" || k == "name" || isEmpty(v))) }
        let parts = shown.keys.sorted().map { "\(label($0)): \(value(c.coll, $0, shown[$0], fields: c.fields, hosts: hosts))" }
            + c.secrets.map { "\(label($0)): \(String(localized: "changed"))" }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    static func ago(_ ms: Double) -> String {
        RelativeDateTimeFormatter().localizedString(for: Date(timeIntervalSince1970: ms / 1000), relativeTo: Date())
    }

    static func who(_ name: String, you: Bool) -> String { you ? String(localized: "You") : name }

    static func who(_ e: HistoryEntry) -> String {
        let device = e.thisDevice ? String(localized: "this device") : String(localized: "device \(String(e.device.prefix(8)))")
        return "\(who(e.authorName, you: e.isYou)) · \(device) · \(ago(e.at))"
    }
}

/// An entry's changes, what they set, and who wrote it where and when.
private struct EntryText: View {
    let entry: HistoryEntry
    /// Shows what a change set: on a record's versions, also for a new record.
    let fields: (HistoryChange) -> Bool
    let hosts: [String: String]

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            ForEach(Array(entry.changes.enumerated()), id: \.offset) { _, c in
                if c.rejected {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(HistoryText.change(c)).font(.subheadline).foregroundStyle(.secondary)
                        Text("Rejected").font(.caption.weight(.semibold)).foregroundStyle(.orange)
                    }
                } else {
                    Text(HistoryText.change(c)).font(.subheadline.weight(.medium)).foregroundStyle(.primary)
                    if fields(c), let f = HistoryText.fields(c, hosts: hosts) {
                        Text(f).font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(4)
                    }
                }
            }
            Text(HistoryText.who(entry)).font(.caption).foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .multilineTextAlignment(.leading)
    }
}

/// Host names of a vault, for tunnels' hosts.
@MainActor private func hostNames(_ app: AppModel, _ vault: String) -> [String: String] {
    Dictionary((app.vaults.first { $0.id == vault }?.hosts ?? []).map { ($0.id, $0.label) }, uniquingKeysWith: { a, _ in a })
}

/// A team's History: deleted records to bring back, and every change, newest first, with ways to go back.
struct TeamHistoryView: View {
    let vault: String
    @EnvironmentObject var app: AppModel
    @State private var entries: [HistoryEntry]?
    @State private var deleted: [DeletedRecord] = []
    @State private var shown = 40
    @State private var restoring: String?
    @State private var target: RollbackTarget?
    @State private var error: String?

    var body: some View {
        let hosts = hostNames(app, vault)
        List {
            if !deleted.isEmpty {
                Section("Deleted") {
                    ForEach(deleted) { d in
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(HistoryText.record(d.coll, d.name)).lineLimit(2)
                                Text(HistoryText.who(d.authorName, you: d.isYou) + " · " + HistoryText.ago(d.at)).font(.caption).foregroundStyle(.secondary)
                            }
                            Spacer()
                            if restoring == d.id {
                                ProgressView()
                            } else {
                                Button("Restore") { Task { await restore(d) } }.buttonStyle(.borderless).disabled(restoring != nil)
                            }
                        }
                    }
                }
            }
            if let entries, !entries.isEmpty {
                Section {
                    ForEach(entries.prefix(shown)) { e in
                        Menu {
                            if e.undoable {
                                Button { target = RollbackTarget(to: ["kind": "undo", "entry": e.id], title: String(localized: "Undo change")) } label: {
                                    Label("Undo this change", systemImage: "arrow.uturn.backward")
                                }
                            }
                            Button { target = RollbackTarget(to: ["kind": "at", "at": Int64(e.at)], title: String(localized: "Go back")) } label: {
                                Label("Go back to this point", systemImage: "clock.arrow.circlepath")
                            }
                            Button { target = RollbackTarget(to: ["kind": "without", "device": e.device, "after": Int64(e.at) - 1], title: String(localized: "Undo device changes")) } label: {
                                Label("Undo this device from here", systemImage: "arrow.uturn.backward.circle")
                            }
                        } label: {
                            EntryText(entry: e, fields: { $0.kind == "changed" }, hosts: hosts)
                        }
                        .tint(.primary)
                    }
                    if entries.count > shown {
                        Button("Show more") { shown += 40 }
                    }
                }
            }
            if let error {
                Text(error).foregroundStyle(.red).font(.footnote)
            }
        }
        .overlay {
            if entries == nil {
                ProgressView()
            } else if entries?.isEmpty == true && deleted.isEmpty {
                ContentUnavailableView("Nothing yet", systemImage: "clock")
            }
        }
        .navigationTitle("History")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await load() }
        .task {
            await load()
            #if DEBUG
            // Screenshots: what going back a few changes would do.
            if Shots.at("team-rollback"), target == nil, let list = entries, !list.isEmpty {
                let e = list[min(4, list.count - 1)]
                target = RollbackTarget(to: ["kind": "at", "at": Int64(e.at)], title: String(localized: "Go back"))
            }
            #endif
        }
        // Again when the team's entries change, here or on another device.
        .onChange(of: app.teamsVersion) { Task { await load() } }
        .sheet(item: $target) { t in RollbackPlanView(vault: vault, target: t) { await load() } }
    }

    private func load() async {
        do {
            let log = try await Core.shared.call("team_log", ["id": vault])
            let gone = try await Core.shared.call("team_deleted", ["id": vault]) as? [[String: Any]] ?? []
            entries = HistoryEntry.list(log).reversed()
            deleted = gone.map(DeletedRecord.init)
            error = nil
        } catch {
            self.error = coreErrorText(error)
            if entries == nil { entries = [] }
        }
    }

    private func restore(_ d: DeletedRecord) async {
        restoring = d.id
        do {
            _ = try await Core.shared.call("team_rollback", ["id": vault, "to": ["kind": "restore", "record": d.id]])
            Haptics.success()
            await app.reload()
            await load()
        } catch {
            self.error = coreErrorText(error)
        }
        restoring = nil
    }
}

/// Every version of one record of a team; each one can come back.
struct RecordHistoryView: View {
    let vault: String
    let record: String
    let name: String
    @EnvironmentObject var app: AppModel
    @Environment(\.dismiss) private var dismiss
    @State private var versions: [HistoryEntry]?
    @State private var target: RollbackTarget?
    @State private var error: String?

    var body: some View {
        let hosts = hostNames(app, vault)
        // The newest version that counted; later entries that were not accepted changed nothing.
        let current = versions?.firstIndex { $0.changes.contains { !$0.rejected } }
        NavigationStack {
            List {
                ForEach(Array((versions ?? []).enumerated()), id: \.element.id) { i, e in
                    let text = EntryText(entry: e, fields: { $0.kind == "changed" || $0.kind == "created" }, hosts: hosts)
                    if e.changes.allSatisfy(\.rejected) {
                        text
                    } else if i == current {
                        HStack(alignment: .top) {
                            text
                            Text("Current").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                        }
                    } else {
                        Menu {
                            Button { target = RollbackTarget(to: ["kind": "record", "record": record, "entry": e.id], title: String(localized: "Restore version")) } label: {
                                Label("Restore this version", systemImage: "arrow.uturn.backward")
                            }
                        } label: { text }
                        .tint(.primary)
                    }
                }
                if let error {
                    Text(error).foregroundStyle(.red).font(.footnote)
                }
            }
            .overlay { if versions == nil && error == nil { ProgressView() } }
            .navigationTitle(String(localized: "History · \(name)"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            .refreshable { await load() }
            .task {
                await load()
                #if DEBUG
                // Screenshots: restoring its first version.
                if Shots.at("team-restore"), target == nil, let first = versions?.last, (versions?.count ?? 0) > 1 {
                    try? await Task.sleep(for: .milliseconds(800))
                    target = RollbackTarget(to: ["kind": "record", "record": record, "entry": first.id], title: String(localized: "Restore version"))
                }
                #endif
            }
            .sheet(item: $target) { t in RollbackPlanView(vault: vault, target: t) { await load() } }
        }
    }

    private func load() async {
        do {
            let all = try await Core.shared.call("team_history", ["id": vault, "record": record])
            versions = HistoryEntry.list(all).reversed()
            error = nil
        } catch {
            self.error = coreErrorText(error)
        }
    }
}

/// What going back would change, and going back.
struct RollbackPlanView: View {
    let vault: String
    let target: RollbackTarget
    let done: () async -> Void
    @EnvironmentObject var app: AppModel
    @Environment(\.dismiss) private var dismiss
    @State private var items: [PlanItem]?
    @State private var busy = false
    @State private var error: String?

    private var allowed: Int { items?.filter(\.allowed).count ?? 0 }

    var body: some View {
        let hosts = hostNames(app, vault)
        NavigationStack {
            List {
                if let items, items.isEmpty {
                    Text("Nothing to change").foregroundStyle(.secondary)
                }
                ForEach(items ?? []) { i in
                    Section {
                        Text(HistoryText.record(i.coll, i.name)).font(.body.weight(.medium))
                        if i.action == "restore" { Text("Comes back").foregroundStyle(.green) }
                        if i.action == "remove" { Text("Gets deleted").foregroundStyle(.red) }
                        if i.action != "remove" {
                            ForEach(i.fields.filter { !HistoryText.hidden.contains($0.field) }, id: \.field) { f in
                                LabeledContent(HistoryText.label(f.field)) {
                                    if f.secret {
                                        Text("changed")
                                    } else {
                                        VStack(alignment: .trailing, spacing: 2) {
                                            Text(HistoryText.value(i.coll, f.field, f.from, hosts: hosts)).strikethrough().foregroundStyle(.secondary)
                                            Text(HistoryText.value(i.coll, f.field, f.to, hosts: hosts)).foregroundStyle(.primary)
                                        }
                                        .font(.callout.monospaced())
                                        .multilineTextAlignment(.trailing)
                                    }
                                }
                            }
                        }
                        if !i.allowed {
                            Text("No edit access: stays as it is").font(.footnote).foregroundStyle(.orange)
                        }
                    }
                }
                if let error {
                    Text(error).foregroundStyle(.red).font(.footnote)
                }
            }
            .overlay { if items == nil && error == nil { ProgressView() } }
            .navigationTitle(target.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    if busy {
                        ProgressView()
                    } else {
                        Button("Go back") { Task { await apply() } }.disabled(allowed == 0)
                    }
                }
            }
            .task {
                do {
                    let plan = try await Core.shared.call("team_rollback_plan", ["id": vault, "to": target.to]) as? [String: Any]
                    items = (plan?["items"] as? [[String: Any]] ?? []).map(PlanItem.init)
                } catch {
                    self.error = coreErrorText(error)
                }
            }
        }
    }

    private func apply() async {
        busy = true
        do {
            _ = try await Core.shared.call("team_rollback", ["id": vault, "to": target.to])
            Haptics.success()
            await app.reload()
            await done()
            dismiss()
        } catch {
            self.error = coreErrorText(error)
            busy = false
        }
    }
}
