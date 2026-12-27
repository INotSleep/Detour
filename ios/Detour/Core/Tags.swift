import Foundation

/// Tags of hosts, and of the snippets that are for hosts with one of them.
enum Tags {
    /// As a person types them: "prod, api".
    static func parse(_ text: String) -> [String] {
        unique(text.split(whereSeparator: { $0 == "," || $0 == "，" }).map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty })
    }

    static func has(_ tags: [String], _ tag: String) -> Bool {
        tags.contains { $0.trimmingCharacters(in: .whitespaces).lowercased() == tag.trimmingCharacters(in: .whitespaces).lowercased() }
    }

    /// Every tag of a list of records (`hosts` as the core shows them), in order.
    static func known(_ records: Any?) -> [String] {
        let all = (records as? [VaultData.JSON] ?? []).flatMap { $0["tags"] as? [String] ?? [] }
        return unique(all).sorted { $0.lowercased() < $1.lowercased() }
    }

    /// A host's tags as they are now: a session keeps the host as it was when it connected.
    static func now(_ host: Host) async -> [String] {
        let hosts = (try? await VaultData.get(host.vaultId))?["hosts"] as? [VaultData.JSON]
        guard let h = hosts?.first(where: { $0["id"] as? String == host.id }) else { return host.tags ?? [] }
        return h["tags"] as? [String] ?? []
    }

    private static func unique(_ tags: [String]) -> [String] {
        var seen = Set<String>()
        return tags.filter { seen.insert($0.lowercased()).inserted }
    }
}
