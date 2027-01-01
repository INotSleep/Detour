import Foundation

/// A group as the hosts screen shows it: its record if it has one, its hosts in order.
struct ListedGroup: Identifiable {
    /// Tells groups apart, including a group of mine and a shared one of the same name.
    let key: String
    /// The group's name; "" for hosts without one.
    let name: String
    var record: HostGroup?
    /// A group of this person's own grouping.
    var mine: MyGroup?
    let hosts: [Host]
    /// In the tree of groups: how many it is inside, whether there are groups inside it, and whether only those name it.
    var depth = 0
    var inner = false
    var implied = false

    var id: String { key }
    /// Its own name, without those it is in.
    var label: String { Groups.leaf(name) }
}

/// Groups of hosts in their order and moving hosts around, as the desktop app does
/// (`src/lib/groups.ts`): the same vault looks and changes the same on every device.
enum Groups {
    typealias JSON = VaultData.JSON

    static func sharedKey(_ name: String) -> String { "s:\(name)" }
    static func mineKey(_ id: String) -> String { "m:\(id)" }
    /// The section of hosts in none of this person's groups.
    static let mineNone = mineKey("none")

    /// A group and those it is in, from the nearest: a group's name is its path, `ORG 1 / Firewalls`
    /// (`detour_core::groups`). Nothing for no group.
    static func up(_ name: String) -> [String] {
        var out: [String] = []
        var n = name
        while !n.isEmpty {
            out.append(n)
            guard let r = n.range(of: " / ", options: .backwards) else { break }
            n = String(n[..<r.lowerBound])
        }
        return out
    }

    private static let separator = " / "

    /// The group a group is in; "" at the top.
    static func parent(_ name: String) -> String { up(name).dropFirst().first ?? "" }
    /// A group's own name, without those it is in.
    static func leaf(_ name: String) -> String { let p = parent(name); return p.isEmpty ? name : String(name.dropFirst(p.count + separator.count)) }
    static func joined(_ parent: String, _ leaf: String) -> String { parent.isEmpty ? leaf : parent + separator + leaf }
    /// Whether `name` is `group` or a group inside it.
    static func within(_ name: String, _ group: String) -> Bool { name == group || name.hasPrefix(group + separator) }
    /// `name` after the group `from` became `to`.
    static func rebase(_ name: String, _ from: String, _ to: String) -> String { within(name, from) ? to + name.dropFirst(from.count) : name }

    /// A path as typed, tidied: no empty names in it, one space around each slash that parts them.
    static func clean(_ typed: String) -> String {
        let chars = Array(typed.trimmingCharacters(in: .whitespacesAndNewlines))
        var names = [""]
        for (i, c) in chars.enumerated() {
            let apart = (i == 0 || chars[i - 1].isWhitespace) && (i + 1 == chars.count || chars[i + 1].isWhitespace)
            if c == "/", chars.count > 1, apart { names.append("") } else { names[names.count - 1].append(c) }
        }
        return names.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }.joined(separator: separator)
    }

    /// Whether there is such a group: named, or only groups inside it are. Case aside, as people read names.
    static func exists(_ names: [String], _ name: String) -> Bool { names.contains { within($0.lowercased(), name.lowercased()) } }
    /// Whether a group can go into `parent`: not into itself, nor where there is one of its name.
    static func canMove(_ names: [String], _ name: String, into parent: String) -> Bool { !within(parent, name) && !exists(names, joined(parent, leaf(name))) }

    /// The new names of the groups inside `name` when it is removed: they move one level up. One that
    /// has a namesake there gets a number: joined with it, its hosts would log in the way of the other.
    static func lifted(_ names: [String], _ name: String) -> [String: String] {
        let above = parent(name)
        let rest = names.filter { !within($0, name) }
        var moved: [String: String] = [:]
        var out: [String: String] = [:]
        for n in names where n != name && within(n, name) {
            guard let child = up(n).first(where: { parent($0) == name }) else { continue }
            if moved[child] == nil {
                let to = joined(above, leaf(child))
                var free = to, i = 2
                while exists(rest + Array(moved.values), free) { free = "\(to) \(i)"; i += 1 }
                moved[child] = free
            }
            out[n] = rebase(n, child, moved[child]!)
        }
        return out
    }

    /// Groups as a tree, each followed by those inside it; of one level, in the order they are listed.
    static func tree(_ listed: [ListedGroup]) -> [ListedGroup] {
        let named = Dictionary(listed.filter { !$0.name.isEmpty }.map { ($0.name, $0) }, uniquingKeysWith: { a, _ in a })
        // A group stands where it is listed; one that isn't, where the first group inside it is.
        var place: [String: Int] = [:]
        for (i, g) in listed.enumerated() {
            for n in up(g.name) {
                if n == g.name { place[n] = i } else if named[n] == nil, place[n] == nil { place[n] = i }
            }
        }
        let inside = Dictionary(grouping: place.keys, by: parent).mapValues { $0.sorted { place[$0]! < place[$1]! } }
        var out: [ListedGroup] = []
        func add(_ name: String, _ depth: Int) {
            let children = inside[name] ?? []
            var g = named[name] ?? ListedGroup(key: "i:\(name)", name: name, hosts: [])
            g.depth = depth
            g.inner = !children.isEmpty
            g.implied = named[name] == nil
            out.append(g)
            for c in children { add(c, depth + 1) }
        }
        for n in inside[""] ?? [] { add(n, 0) }
        return out + listed.filter { $0.name.isEmpty }
    }

    static func isNoGroup(_ g: String) -> Bool { g.isEmpty || g == "Без группы" || g == "No group" }
    private static func nameOf(_ h: Host) -> String { isNoGroup(h.group) ? "" : h.group }
    private static func nameOf(_ h: JSON) -> String { let g = h["group"] as? String ?? ""; return isNoGroup(g) ? "" : g }

    /// Hosts by their order; those without one keep the order they come in, after the rest.
    static func sortHosts(_ hosts: [Host]) -> [Host] {
        hosts.enumerated().sorted { a, b in
            let x = a.element.order ?? .infinity, y = b.element.order ?? .infinity
            return x != y ? x < y : a.offset < b.offset
        }.map(\.element)
    }

    /// The groups of a vault in order: those with a record by their order (empty ones too, unless
    /// `withEmpty` is off), then groups only hosts name, by name, then hosts without a group.
    static func list(_ hosts: [Host], _ groups: [HostGroup], withEmpty: Bool = true) -> [ListedGroup] {
        var byName: [String: [Host]] = [:]
        var names: [String] = []
        for h in hosts {
            let n = nameOf(h)
            if byName[n] == nil { names.append(n) }
            byName[n, default: []].append(h)
        }
        let recorded = groups.enumerated().sorted { ($0.element.order ?? 0, $0.offset) < ($1.element.order ?? 0, $1.offset) }.map(\.element)
        var out = recorded.filter { withEmpty || byName[$0.name] != nil }.map {
            ListedGroup(key: sharedKey($0.name), name: $0.name, record: $0, hosts: sortHosts(byName[$0.name] ?? []))
        }
        let known = Set(recorded.map(\.name))
        for n in names.filter({ !$0.isEmpty && !known.contains($0) }).sorted(by: { $0.localizedCompare($1) == .orderedAscending }) {
            out.append(ListedGroup(key: sharedKey(n), name: n, hosts: sortHosts(byName[n]!)))
        }
        if let none = byName[""] { out.append(ListedGroup(key: sharedKey(""), name: "", hosts: sortHosts(none))) }
        return out
    }

    /// Groups of mine in their order, then my own "No group": its hosts in my order, then hosts
    /// placed nowhere yet (new ones) in the shared order. Shared groups are not mixed in.
    static func listMine(_ hosts: [Host], _ layout: [MyGroup], _ groups: [HostGroup], withEmpty: Bool = true) -> [ListedGroup] {
        let byId = Dictionary(hosts.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
        var placed = Set<String>()
        func take(_ ids: [String]) -> [Host] { ids.compactMap { byId[$0] }.filter { placed.insert($0.id).inserted } }
        var out: [ListedGroup] = []
        for g in layout where !g.name.isEmpty {
            let list = take(g.hosts)
            if withEmpty || !list.isEmpty { out.append(ListedGroup(key: mineKey(g.id), name: g.name, mine: g, hosts: list)) }
        }
        let none = layout.first { $0.name.isEmpty }
        let ordered = take(none?.hosts ?? [])
        let rest = list(hosts.filter { !placed.contains($0.id) }, groups, withEmpty: false).flatMap(\.hosts)
        let all = ordered + rest
        if !all.isEmpty { out.append(ListedGroup(key: mineNone, name: "", mine: none, hosts: all)) }
        return out
    }

    /// A grouping of mine that starts as the shared one.
    static func layoutFrom(_ hosts: [Host], _ groups: [HostGroup]) -> [MyGroup] {
        list(hosts, groups).filter { !$0.name.isEmpty }.map { MyGroup(id: PersonalVault.newId(), name: $0.name, hosts: $0.hosts.map(\.id)) }
    }

    /// A number between two places (either may be missing).
    private static func between(_ a: Double?, _ b: Double?) -> Double {
        switch (a, b) {
        case (nil, nil): 1
        case (nil, let b?): b - 1
        case (let a?, nil): a + 1
        case (let a?, let b?): (a + b) / 2
        }
    }

    /// Moving a host into `group` before `before` (or last): the hosts whose group or place change,
    /// by id. Hosts of that group without a place get one first, in the order they are shown, so
    /// the move lands where it was dropped.
    static func moved(_ hosts: [Host], host: String, to group: String, before: String?) -> [String: (group: String, order: Double)] {
        let target = sortHosts(hosts.filter { $0.id != host && nameOf($0) == group })
        var places: [String: Double] = [:]
        if target.contains(where: { $0.order == nil }) { for (i, h) in target.enumerated() { places[h.id] = Double(i + 1) } }
        func placeOf(_ h: Host) -> Double? { places[h.id] ?? h.order }
        let at = before.flatMap { b in target.firstIndex { $0.id == b } } ?? target.count
        let order = between(at > 0 ? placeOf(target[at - 1]) : nil, at < target.count ? placeOf(target[at]) : nil)
        var out = places.mapValues { (group: group, order: $0) }
        out[host] = (group, order)
        return out
    }

    /// The hosts with `moved`'s changes, to show them at once.
    static func applied(_ hosts: [Host], _ changes: [String: (group: String, order: Double)]) -> [Host] {
        hosts.map { h in
            guard let c = changes[h.id] else { return h }
            var h = h
            h = Host(id: h.id, group: c.group, label: h.label, address: h.address, port: h.port, user: h.user, own: h.own, order: c.order, vaultId: h.vaultId, access: h.access, groupUser: h.groupUser, tags: h.tags)
            return h
        }
    }

    /// Saves `moved`'s changes in a vault's data.
    static func moveHosts(_ vault: String, _ changes: [String: (group: String, order: Double)]) async throws {
        try await VaultData.edit(vault) { v in
            v["hosts"] = (v["hosts"] as? [JSON] ?? []).map { h in
                var h = h
                if let id = h["id"] as? String, let c = changes[id] { h["group"] = c.group; h["order"] = c.order }
                return h
            }
        }
    }

    /// Records for every group shown, so each has a place to keep.
    private static func withRecords(_ v: JSON) -> [JSON] {
        var groups = v["groups"] as? [JSON] ?? []
        let known = Set(groups.compactMap { $0["name"] as? String })
        var seen = Set<String>()
        let missing = (v["hosts"] as? [JSON] ?? []).map(nameOf).filter { !$0.isEmpty && !known.contains($0) && seen.insert($0).inserted }
            .sorted { $0.localizedCompare($1) == .orderedAscending }
        var last = max(0, groups.compactMap { ($0["order"] as? NSNumber)?.doubleValue }.max() ?? 0)
        for name in missing {
            last += 1
            groups.append(["id": PersonalVault.newId(), "name": name, "order": last])
        }
        return groups
    }

    private static func order(_ g: JSON) -> Double { (g["order"] as? NSNumber)?.doubleValue ?? 0 }
    private static func name(_ g: JSON) -> String { g["name"] as? String ?? "" }
    private static func names(_ v: JSON) -> [String] {
        var seen = Set<String>()
        return ((v["groups"] as? [JSON] ?? []).map(name) + (v["hosts"] as? [JSON] ?? []).map(nameOf)).filter { !$0.isEmpty && seen.insert($0).inserted }
    }

    /// Gives a vault's groups other names: their records and their hosts.
    private static func rename(_ v: inout JSON, _ to: (String) -> String) {
        v["groups"] = (v["groups"] as? [JSON] ?? []).map { g in var g = g; g["name"] = to(name(g)); return g }
        v["hosts"] = (v["hosts"] as? [JSON] ?? []).map { h in
            var h = h
            let n = nameOf(h)
            if !n.isEmpty, to(n) != n { h["group"] = to(n) }
            return h
        }
    }

    /// A new group, last; one that only groups inside it named gets a record where it stands, and
    /// one that has a record keeps it.
    static func addGroup(_ vault: String, _ name: String) async throws {
        try await VaultData.edit(vault) { v in
            var groups = withRecords(v)
            if !groups.contains(where: { Self.name($0) == name }) {
                let sorted = groups.sorted { order($0) < order($1) }
                let at = sorted.firstIndex { within(Self.name($0), name) } ?? sorted.count
                let place = between(at > 0 ? order(sorted[at - 1]) : nil, at < sorted.count ? order(sorted[at]) : nil)
                groups.append(["id": PersonalVault.newId(), "name": name, "order": place])
            }
            v["groups"] = groups
        }
    }

    /// A change of the groups, to be taken back: what each group and host was, and what it became.
    struct Undo {
        fileprivate var groups: [JSON] = []
        fileprivate var hosts: [String: String] = [:]
        fileprivate var groupsAfter: [String: JSON] = [:]
        fileprivate var hostsAfter: [String: String] = [:]
    }

    private static func groupsOfHosts(_ v: JSON) -> [String: String] {
        Dictionary((v["hosts"] as? [JSON] ?? []).compactMap { h in (h["id"] as? String).map { ($0, nameOf(h)) } }, uniquingKeysWith: { a, _ in a })
    }

    private static func change(_ vault: String, _ edit: (inout JSON) -> Void) async throws -> Undo {
        var undo = Undo()
        try await VaultData.edit(vault) { v in
            undo.groups = v["groups"] as? [JSON] ?? []
            undo.hosts = groupsOfHosts(v)
            edit(&v)
            undo.groupsAfter = Dictionary((v["groups"] as? [JSON] ?? []).compactMap { g in (g["id"] as? String).map { ($0, g) } }, uniquingKeysWith: { a, _ in a })
            undo.hostsAfter = groupsOfHosts(v)
        }
        return undo
    }

    /// Takes a change back: what still is as it left it goes to what it was; what changed since stays.
    static func undo(_ vault: String, _ u: Undo) async throws {
        try await VaultData.edit(vault) { v in
            let was = Dictionary(u.groups.compactMap { g in (g["id"] as? String).map { ($0, g) } }, uniquingKeysWith: { a, _ in a })
            let now = v["groups"] as? [JSON] ?? []
            let back = now.map { g -> JSON in
                guard let id = g["id"] as? String, let b = was[id], let a = u.groupsAfter[id] else { return g }
                var g = g
                if name(a) != name(b), name(g) == name(a) { g["name"] = name(b) }
                if order(a) != order(b), order(g) == order(a) { g["order"] = order(b) }
                return g
            }
            let here = Set(now.compactMap { $0["id"] as? String })
            v["groups"] = back + u.groups.filter { g in (g["id"] as? String).map { u.groupsAfter[$0] == nil && !here.contains($0) } ?? false }
            v["hosts"] = (v["hosts"] as? [JSON] ?? []).map { h in
                var h = h
                if let id = h["id"] as? String, let b = u.hosts[id], let a = u.hostsAfter[id], a != b, nameOf(h) == a { h["group"] = b }
                return h
            }
        }
    }

    /// Renames a group (its whole path), with the groups inside it and the hosts of all of them.
    static func renameGroup(_ vault: String, from: String, to: String) async throws {
        _ = try await change(vault) { v in rename(&v) { rebase($0, from, to) } }
    }

    /// Moves a group, with those inside it, into another (`parent`; "": to the top), last there.
    static func moveGroup(_ vault: String, _ group: String, into parent: String) async throws -> Undo {
        try await change(vault) { v in
            let to = joined(parent, leaf(group))
            v["groups"] = withRecords(v)
            rename(&v) { rebase($0, group, to) }
            let sorted = (v["groups"] as? [JSON] ?? []).sorted { order($0) < order($1) }
            let branch = sorted.filter { within(name($0), to) }, rest = sorted.filter { !within(name($0), to) }
            let at = parent.isEmpty ? rest.count : (rest.lastIndex { within(name($0), parent) }.map { $0 + 1 } ?? rest.count)
            // Next to each other between the two: an older version lists them all in one row.
            let n = Double(branch.count)
            let high = at < rest.count ? order(rest[at]) : nil
            let low = at > 0 ? order(rest[at - 1]) : (high ?? n + 1) - n - 1
            let step = high.map { ($0 - low) / (n + 1) } ?? 1
            var places: [String: Double] = [:]
            for (i, g) in branch.enumerated() { if let id = g["id"] as? String { places[id] = low + step * Double(i + 1) } }
            v["groups"] = (v["groups"] as? [JSON] ?? []).map { g in var g = g; if let id = g["id"] as? String, let o = places[id] { g["order"] = o }; return g }
        }
    }

    /// Removes a group: its hosts and the groups inside it move one level up.
    static func removeGroup(_ vault: String, _ group: String) async throws -> Undo {
        try await change(vault) { v in
            let lift = lifted(names(v), group)
            v["groups"] = (v["groups"] as? [JSON] ?? []).filter { name($0) != group }
            rename(&v) { $0 == group ? parent(group) : lift[$0] ?? $0 }
        }
    }

    // MARK: this person's own grouping of a team's hosts

    static func saveLayout(_ team: String, _ layout: [MyGroup]) async throws {
        let groups: [[String: Any]] = layout.map { ["id": $0.id, "name": $0.name, "hosts": $0.hosts] }
        _ = try await Core.shared.call("layout_set", ["id": team, "layout": ["groups": groups]])
    }

    /// Moves a host into a group of mine, or into my "No group", before `before` (or last).
    static func mineMoveHost(_ layout: [MyGroup], _ listed: [ListedGroup], host: String, to key: String, before: String?) -> [MyGroup] {
        var groups = layout.map { g in MyGroup(id: g.id, name: g.name, hosts: g.hosts.filter { $0 != host }) }
        var i = groups.firstIndex { !$0.name.isEmpty && mineKey($0.id) == key }
        if key == mineNone {
            // The whole section keeps the order shown, so the host lands where it was dropped.
            let shown = (listed.first { $0.key == mineNone }?.hosts ?? []).map(\.id).filter { $0 != host }
            if let n = groups.firstIndex(where: { $0.name.isEmpty }) {
                groups[n].hosts = shown
                i = n
            } else {
                groups.append(MyGroup(id: PersonalVault.newId(), name: "", hosts: shown))
                i = groups.count - 1
            }
        }
        guard let i else { return layout }
        let at = before.flatMap { groups[i].hosts.firstIndex(of: $0) } ?? groups[i].hosts.count
        groups[i].hosts.insert(host, at: at)
        return groups
    }

    static func mineAdd(_ layout: [MyGroup], _ name: String) -> [MyGroup] { layout + [MyGroup(id: PersonalVault.newId(), name: name, hosts: [])] }

    /// My grouping with a group of its own where only a path named it, and that group.
    static func mineReal(_ layout: [MyGroup], _ name: String) -> (layout: [MyGroup], group: MyGroup) {
        if let g = layout.first(where: { $0.name == name }) { return (layout, g) }
        let g = MyGroup(id: PersonalVault.newId(), name: name, hosts: [])
        var next = layout
        next.insert(g, at: layout.firstIndex { within($0.name, name) } ?? layout.count)
        return (next, g)
    }

    /// Renames a group of mine (its whole path), with those inside it.
    static func mineRename(_ layout: [MyGroup], from: String, to: String) -> [MyGroup] {
        layout.map { $0.name.isEmpty ? $0 : MyGroup(id: $0.id, name: rebase($0.name, from, to), hosts: $0.hosts) }
    }

    /// Moves a group of mine, with those inside it, into another (`parent`; "": to the top), last there.
    static func mineMove(_ layout: [MyGroup], _ name: String, into parent: String) -> [MyGroup] {
        let to = joined(parent, leaf(name))
        let all = mineRename(layout, from: name, to: to)
        let branch = all.filter { !$0.name.isEmpty && within($0.name, to) }
        var rest = all.filter { $0.name.isEmpty || !within($0.name, to) }
        let last = parent.isEmpty ? nil : rest.lastIndex { !$0.name.isEmpty && within($0.name, parent) }
        rest.insert(contentsOf: branch, at: last.map { $0 + 1 } ?? rest.firstIndex { $0.name.isEmpty } ?? rest.count)
        return rest
    }

    /// Removes a group of mine: its hosts and the groups inside it move one level up, from the top to "No group".
    static func mineRemove(_ layout: [MyGroup], _ name: String) -> [MyGroup] {
        let lift = lifted(layout.map(\.name).filter { !$0.isEmpty }, name)
        let hosts = layout.filter { $0.name == name }.flatMap(\.hosts)
        let rest = layout.filter { $0.name != name }.map { MyGroup(id: $0.id, name: lift[$0.name] ?? $0.name, hosts: $0.hosts) }
        let above = parent(name)
        if above.isEmpty || hosts.isEmpty { return rest }
        let (real, into) = mineReal(rest, above)
        return real.map { $0.id == into.id ? MyGroup(id: $0.id, name: $0.name, hosts: $0.hosts + hosts) : $0 }
    }
}
