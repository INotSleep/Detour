#if DEBUG
import SwiftTerm
import UIKit

/// Screenshots (debug builds only): launched with `-shot <screen>`, the app fills a vault of its own
/// (a folder apart from the usual one) with sample hosts, keys and snippets and opens that
/// screen; the team screens add a team with members and history first. `scripts/screenshots.sh`
/// runs it in the simulator with a key for the Mac it runs on (`DETOUR_SHOTS_KEY`,
/// `DETOUR_SHOTS_USER`), so the terminal and the files are real, and keys with certificates made
/// that day (`DETOUR_SHOTS_CERTS`, see scripts/shot-certs.sh).
enum Shots {
    static let screen: String? = {
        let a = ProcessInfo.processInfo.arguments
        guard let i = a.firstIndex(of: "-shot"), i + 1 < a.count else { return nil }
        return a[i + 1]
    }()

    static func at(_ names: String...) -> Bool { screen.map(names.contains) ?? false }

    /// The host the terminal and the files open: the Mac the simulator runs on.
    static let localLabel = "build-mac"
    static let teamName = "Platform"
    private static let password = "screenshots only"
    private static var env: [String: String] { ProcessInfo.processInfo.environment }

    /// The core's folder while taking screenshots: never the usual vault. Making a vault starts
    /// from none each time.
    static let dataDir: URL? = {
        guard let screen else { return nil }
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        let dir = base.appendingPathComponent(screen == "setup" ? "DetourShotsSetup" : "DetourShots", isDirectory: true)
        if screen == "setup" { try? FileManager.default.removeItem(at: dir) }
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }()

    /// The keys with certificates: a name, a certificate line and the private key, apart by `---`.
    private static var certified: [(name: String, certificate: String, key: String)] {
        (env["DETOUR_SHOTS_CERTS"] ?? "").replacingOccurrences(of: "\r", with: "").components(separatedBy: "\n---\n").compactMap { block in
            let lines = block.trimmingCharacters(in: .whitespacesAndNewlines).components(separatedBy: "\n")
            guard lines.count > 2 else { return nil }
            return (lines[0], lines[1], lines.dropFirst(2).joined(separator: "\n") + "\n")
        }
    }

    /// A certificate as a person pastes it into the sheet (the first one given).
    static var pastedCertificate: String { certified.first?.certificate ?? "" }

    /// The sample vault, made on the first launch and unlocked on the next ones (left locked for
    /// the lock screen).
    static func prepare() async {
        guard let screen, screen != "setup", let dataDir else { return }
        let st = try? await Core.shared.call("vault_status", as: VaultStatus.self)
        if st?.initialized != true {
            _ = try? await Core.shared.call("vault_create", ["masterPassword": password])
        } else if st?.unlocked != true {
            _ = try? await Core.shared.call("vault_unlock", ["masterPassword": password])
        }
        // Filled once (every drag case starts from the same groups); the team only for its screens,
        // so that the others look as before it.
        let filled = dataDir.appendingPathComponent("filled")
        if screen == "drag" || !FileManager.default.fileExists(atPath: filled.path) {
            await seed()
            FileManager.default.createFile(atPath: filled.path, contents: Data())
        }
        if screen.hasPrefix("team") { await seedTeam() }
        // Every screen starts on the personal vault's hosts.
        UserDefaults.standard.set(VaultData.personal, forKey: "hostsVault")
        if screen == "lock" { _ = try? await Core.shared.call("vault_lock") }
        log("== case \(dragCase)")
    }

    private static func host(_ label: String, _ group: String, _ address: String, _ user: String, key: String? = nil, jump: String? = nil) -> PersonalVault.JSON {
        var h: PersonalVault.JSON = ["id": PersonalVault.newId(), "label": label, "group": group, "address": address, "port": 22, "user": user, "tags": [String](),
                                     "auth": key.map { ["type": "key", "keyId": $0] } ?? ["type": "password"]]
        if let jump { h["proxy"] = ["type": "jump", "hostId": jump] }
        return h
    }

    private static func seed() async {
        let had = Set(((try? await PersonalVault.get())?["keys"] as? [PersonalVault.JSON] ?? []).compactMap { $0["name"] as? String })
        if !had.contains(localLabel), let pem = env["DETOUR_SHOTS_KEY"] {
            _ = try? await Core.shared.call("key_import", ["vaultId": "personal", "name": localLabel, "text": pem, "remember": true])
        }
        if !had.contains("deploy") {
            _ = try? await Core.shared.call("key_generate", ["vaultId": "personal", "name": "deploy", "algorithm": "ed25519", "remember": true])
        }
        for c in certified where !had.contains(c.name) {
            _ = try? await Core.shared.call("key_import", ["vaultId": "personal", "name": c.name, "text": c.key, "remember": true, "certificate": c.certificate])
        }
        let keys = ((try? await PersonalVault.get())?["keys"] as? [PersonalVault.JSON]) ?? []
        func key(_ name: String) -> String? { keys.first { $0["name"] as? String == name }?["id"] as? String }
        let bastion = host("bastion", "Production", "203.0.113.10", "ops")
        var hosts = [
            host("web-1", "Production", "10.0.1.11", "deploy", key: key("ci-deploy")),
            host("web-2", "Production", "10.0.1.12", "deploy", jump: bastion["id"] as? String),
            // Its key's certificate doesn't let in postgres: the editor says so.
            host("db-primary", "Production", "10.0.2.5", "postgres", key: key("ci-deploy")),
            bastion,
            host("staging", "Staging", "staging.acme.io", "deploy"),
            host("ci-runner", "Staging", "10.0.9.3", "runner", key: key("deploy")),
            host(localLabel, "Lab", "127.0.0.1", env["DETOUR_SHOTS_USER"] ?? "deploy", key: key(localLabel)),
        ]
        for (label, tags) in ["web-1": ["nginx", "prod"], "db-primary": ["postgres", "prod"]] {
            if let i = hosts.firstIndex(where: { $0["label"] as? String == label }) { hosts[i]["tags"] = tags }
        }
        func hostId(_ label: String) -> Any { hosts.first { $0["label"] as? String == label }?["id"] ?? "" }
        let snippets: [PersonalVault.JSON] = [
            ["id": PersonalVault.newId(), "name": "Disk usage", "command": "df -h"],
            ["id": PersonalVault.newId(), "name": "Top processes", "command": "ps aux | sort -rk 3 | head"],
            ["id": PersonalVault.newId(), "name": "Follow nginx logs", "command": "journalctl -fu nginx", "tags": ["nginx"]],
            ["id": PersonalVault.newId(), "name": "Restart nginx", "command": "sudo systemctl restart nginx", "tags": ["nginx"]],
        ]
        try? await PersonalVault.edit { v in
            v["hosts"] = hosts
            v["snippets"] = snippets
            // The drag test (UITests/DragTests.swift): empty groups between the others.
            let groups = screen == "drag" ? ["Empty A", "Production", "Empty B", "Staging", "Empty C", "Lab"] : ["Production", "Staging", "Lab"]
            v["groups"] = groups.enumerated().map { i, name in
                ["id": PersonalVault.newId(), "name": name, "order": Double(i + 1)] as PersonalVault.JSON
            }
            v["proxies"] = [
                ["id": PersonalVault.newId(), "name": "Office SOCKS", "kind": ["type": "socks5", "address": "10.20.0.1", "port": 1080, "user": ""] as PersonalVault.JSON],
                ["id": PersonalVault.newId(), "name": "Corporate HTTP", "kind": ["type": "http", "address": "proxy.acme.lan", "port": 3128, "user": ""] as PersonalVault.JSON],
            ] as [PersonalVault.JSON]
            v["tunnels"] = [
                ["id": PersonalVault.newId(), "name": "Postgres", "kind": "local", "bindPort": 5432, "viaHostId": hostId("db-primary"), "target": "127.0.0.1:5432"],
                ["id": PersonalVault.newId(), "name": "Grafana", "kind": "local", "bindPort": 3000, "viaHostId": hostId("web-1"), "target": "10.0.3.7:3000"],
            ] as [PersonalVault.JSON]
        }
    }

    /// A team kept in a folder here, with members and a few changes to look back on.
    private static func seedTeam() async {
        func teamId() async -> String? {
            let teams = (try? await Core.shared.call("teams_list") as? [PersonalVault.JSON]) ?? []
            return teams.first { ($0["view"] as? PersonalVault.JSON)?["name"] as? String == teamName }?["id"] as? String
        }
        guard await teamId() == nil, let dataDir else { return }
        let dir = dataDir.appendingPathComponent("teams/platform")
        try? FileManager.default.createDirectory(at: dir.deletingLastPathComponent(), withIntermediateDirectories: true)
        guard let recovery = try? await Core.shared.call("recovery_key_new") as? String else { return }
        _ = try? await Core.shared.call("team_create", ["path": dir.path, "name": teamName, "myName": "Alex Morgan", "recoveryKey": recovery])
        guard let id = await teamId() else { return }
        let members = [
            ("Maria Ivanova", "admin", "detour17n7qfddalov3kmh7yqk5v6xy46tuipi7oxdyod45rld274xfjnjca6jwjnvl2csuhcbf5fchqpdatxsvxqe5mzkduaavuicc2cqqmvz4jlcsc"),
            ("Daniel Kim", "member", "detour1gvxiarz37ep642nifflywbu6mquf6cbgahqjji2wezpwee4q5jjeiiyepzggpoqcgksc3m4rkwuawpoq2ibing3akqejyezgwbpbjio6lsruk"),
            ("Priya Shah", "member", "detour1gdl447izk2tdvybcpuujxzzptdryfyg7t2d76xh455hgrkrh4qextnn7repc2vnhif6eu3r2rfxms737bei5dqb5fem7hmdchwtpc45i2xyku"),
        ]
        for (name, role, detourId) in members {
            _ = try? await Core.shared.call("team_member_add", ["id": id, "detourId": detourId, "name": name, "role": role, "access": role == "admin" ? "edit" : "secret"])
        }
        let api1 = host("api-1", "API", "10.1.0.11", "deploy")
        let redis = host("redis", "Data", "10.1.0.30", "deploy")
        let jenkins = host("old-jenkins", "CI", "10.1.0.90", "jenkins")
        func change(_ edit: (inout [PersonalVault.JSON]) -> Void) async {
            try? await VaultData.edit(id) { v in
                var hosts = v["hosts"] as? [PersonalVault.JSON] ?? []
                edit(&hosts)
                v["hosts"] = hosts
            }
        }
        func set(_ hosts: inout [PersonalVault.JSON], _ host: PersonalVault.JSON, _ field: String, _ value: Any) {
            if let i = hosts.firstIndex(where: { $0["id"] as? String == host["id"] as? String }) { hosts[i][field] = value }
        }
        await change { $0 += [api1, host("api-2", "API", "10.1.0.12", "deploy"), redis, jenkins] }
        try? await VaultData.edit(id) { v in
            v["snippets"] = (v["snippets"] as? [PersonalVault.JSON] ?? []) + [["id": PersonalVault.newId(), "name": "Deploy API", "command": "./deploy.sh api --rolling"] as PersonalVault.JSON]
        }
        await change { set(&$0, api1, "address", "10.1.0.21") }
        await change { set(&$0, redis, "label", "redis-cache") }
        await change { hosts in hosts.removeAll { $0["id"] as? String == jenkins["id"] as? String } }
        await change { $0.append(host("grafana", "Monitoring", "10.1.0.40", "deploy")) }
        await change { set(&$0, api1, "user", "api") }
    }

    /// The team made for the screenshots.
    @MainActor static func team(_ app: AppModel) -> VaultHosts? { app.vaults.first { $0.team && $0.name == teamName } }

    /// The drag test's case (`-dragcase`), for its record.
    static let dragCase: String = {
        let a = ProcessInfo.processInfo.arguments
        guard let i = a.firstIndex(of: "-dragcase"), i + 1 < a.count else { return "" }
        return a[i + 1]
    }()

    /// A line in Documents/drag.txt (the drag test reads it back).
    static func log(_ line: String) {
        guard screen == "drag", let dir = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first else { return }
        let url = dir.appendingPathComponent("drag.txt")
        let old = (try? String(contentsOf: url, encoding: .utf8)) ?? ""
        try? (old + line + "\n").write(to: url, atomically: true, encoding: .utf8)
    }

    /// What the terminal shows: a few everyday commands on the Mac (scripts/screenshots.sh puts
    /// the log there), short enough for a phone's width.
    static let terminalCommands = "clear\ndf -h / | awk '{print $2, $4, $5}'\ntail -n 7 logs/app.log"

    /// The terminal's whole buffer with its size and cursor, added to Documents/<screen>.txt: the
    /// text itself, which a screenshot can't tell from its drawing.
    @MainActor static func dump(_ session: TerminalSession?, _ label: String) {
        guard let view = session?.view, let screen,
              let dir = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first else { return }
        let s = view.terminalStateSnapshot()
        var text = "== \(label): \(s.dimensions.cols)x\(s.dimensions.rows) cursor \(s.cursor.col),\(s.cursor.row) viewport \(s.viewportRow) bounds \(view.bounds.height) offset \(view.contentOffset.y)\n"
        text += String(decoding: view.getBufferAsData(), as: UTF8.self)
        let url = dir.appendingPathComponent("\(screen).txt")
        let old = (try? String(contentsOf: url, encoding: .utf8)) ?? ""
        try? (old + text).write(to: url, atomically: true, encoding: .utf8)
    }
}
#endif
