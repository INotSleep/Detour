import Foundation

/// Changes to a vault (the personal one or a team's), the way the desktop app makes them: the
/// vault as the core last showed it, changed, and put back with what it was (`base`), so only these
/// changes apply.
enum VaultData {
    typealias JSON = [String: Any]
    static let personal = "personal"

    static func get(_ vault: String) async throws -> JSON {
        if vault == personal { return try await Core.shared.call("vault_get") as? JSON ?? [:] }
        let teams = try await Core.shared.call("teams_list") as? [JSON] ?? []
        let view = teams.first { $0["id"] as? String == vault }?["view"] as? JSON
        return view?["data"] as? JSON ?? [:]
    }

    /// Reads the vault, lets `change` edit it, and saves the result.
    static func edit(_ vault: String, _ change: (inout JSON) throws -> Void) async throws {
        let base = try await get(vault)
        var next = base
        try change(&next)
        if vault == personal {
            _ = try await Core.shared.call("vault_put", ["update": pick(next), "base": pick(base)])
        } else {
            _ = try await Core.shared.call("team_put", ["id": vault, "update": pick(next), "base": pick(base)])
        }
    }

    private static func pick(_ d: JSON) -> JSON {
        ["hosts": d["hosts"] ?? [], "keys": d["keys"] ?? [], "snippets": d["snippets"] ?? [], "tunnels": d["tunnels"] ?? [], "proxies": d["proxies"] ?? [], "groups": d["groups"] ?? []]
    }

    /// Adds `host`, or replaces the one with its id.
    static func save(host: JSON, in vault: String) async throws {
        try await edit(vault) { v in
            var hosts = v["hosts"] as? [JSON] ?? []
            if let i = hosts.firstIndex(where: { $0["id"] as? String == host["id"] as? String }) { hosts[i] = host } else { hosts.append(host) }
            v["hosts"] = hosts
        }
    }

    /// Removes a host; returns it as it was, for Undo.
    @discardableResult
    static func remove(host id: String, in vault: String) async throws -> JSON? {
        var removed: JSON?
        try await edit(vault) { v in
            var hosts = v["hosts"] as? [JSON] ?? []
            if let i = hosts.firstIndex(where: { $0["id"] as? String == id }) { removed = hosts.remove(at: i) }
            v["hosts"] = hosts
        }
        return removed
    }
}

/// Changes to the personal vault.
enum PersonalVault {
    typealias JSON = [String: Any]

    static func get() async throws -> JSON { try await VaultData.get(VaultData.personal) }

    /// Reads the vault, lets `change` edit it, and saves the result.
    static func edit(_ change: (inout JSON) throws -> Void) async throws { try await VaultData.edit(VaultData.personal, change) }

    static func newId() -> String { UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased() }

    // MARK: hosts

    /// A host of the personal vault as JSON, for its editor.
    static func host(_ id: String) async throws -> JSON? {
        (try await get()["hosts"] as? [JSON])?.first { $0["id"] as? String == id }
    }

    /// Adds `host`, or replaces the one with its id.
    static func save(host: JSON) async throws { try await VaultData.save(host: host, in: VaultData.personal) }

    /// Removes a host; returns it as it was, for Undo.
    @discardableResult
    static func remove(host id: String) async throws -> JSON? { try await VaultData.remove(host: id, in: VaultData.personal) }

    // MARK: keys

    static func remove(key id: String) async throws {
        try await edit { v in
            v["keys"] = (v["keys"] as? [JSON] ?? []).filter { $0["id"] as? String != id }
        }
    }
}

/// A key of the personal vault as the core shows it.
struct SshKey: Decodable, Identifiable, Hashable {
    let id: String
    let name: String
    let algorithm: String
    let bits: Int?
    let fingerprint: String
    let publicKey: String
    let hasPassphrase: Bool
    /// Its OpenSSH user certificate, when it has one.
    let certificate: KeyCertificate?

    var kind: String {
        switch algorithm {
        case "ed25519": "Ed25519"
        case "rsa": bits.map { "RSA \($0)" } ?? "RSA"
        case "ecdsa": "ECDSA"
        default: algorithm
        }
    }
}

/// A key's OpenSSH user certificate (`ssh-keygen -s`), as the core reads it.
struct KeyCertificate: Decodable, Hashable {
    let keyId: String
    /// The users it lets the key log in as; empty for any.
    let principals: [String]
    /// Unix ms; 0 for always.
    let validAfter: Double
    /// Unix ms; nil for forever.
    let validBefore: Double?
    let caFingerprint: String
    /// `valid`, `expiresSoon`, `notYetValid` or `expired`, as of when the key was read.
    let state: String

    var users: String { principals.isEmpty ? String(localized: "Any user") : principals.joined(separator: ", ") }

    var stateText: String {
        switch state {
        case "expiresSoon": String(localized: "Expires soon")
        case "notYetValid": String(localized: "Not yet valid")
        case "expired": String(localized: "Expired")
        default: String(localized: "Valid")
        }
    }

    /// Something to look at: it doesn't work, or soon won't.
    var warns: Bool { state != "valid" }

    /// When it is valid.
    var validity: String {
        let date = { (ms: Double) in Date(timeIntervalSince1970: ms / 1000).formatted(date: .abbreviated, time: .omitted) }
        switch (validAfter > 0, validBefore) {
        case (true, let before?): return "\(date(validAfter)) - \(date(before))"
        case (false, let before?): return String(localized: "Valid until \(date(before))")
        case (true, nil): return String(localized: "From \(date(validAfter))")
        case (false, nil): return String(localized: "No expiry")
        }
    }
}

/// The certificate a host logs in with (`host_certificate`).
struct HostCertificate: Decodable {
    let keyName: String
    let user: String
    /// It lets the key in as the host's user.
    let forUser: Bool
    let certificate: KeyCertificate
}

struct VaultKeys: Decodable {
    let keys: [SshKey]
    let hosts: [HostAuth]

    struct HostAuth: Decodable {
        let id: String
        let label: String
        let auth: Auth
    }

    struct Auth: Decodable {
        let type: String
        let keyId: String?
    }

    func users(of key: SshKey) -> [String] {
        hosts.filter { $0.auth.type == "key" && $0.auth.keyId == key.id }.map(\.label)
    }
}
