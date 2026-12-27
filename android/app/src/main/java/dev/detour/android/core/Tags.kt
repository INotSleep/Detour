package dev.detour.android.core

/** Tags of hosts, and of the snippets that are for hosts with one of them. */
object Tags {
    fun of(m: Map<String, Any?>): List<String> = m["tags"].list().mapNotNull { it as? String }

    /** As a person types them: "prod, api". */
    fun parse(text: String): List<String> = text.split(',', '，').map { it.trim() }.filter { it.isNotEmpty() }.distinctBy { it.lowercase() }

    fun has(tags: List<String>, tag: String) = tags.any { it.trim().equals(tag.trim(), ignoreCase = true) }

    /** Every tag of a list of records (`hosts` as the core shows them), in order. */
    fun known(records: Any?): List<String> = records.list().flatMap { of(it.obj()) }.distinctBy { it.lowercase() }.sortedBy { it.lowercase() }

    /** A host's tags as they are now: a session keeps the host as it was when it connected. */
    suspend fun now(host: Host): List<String> =
        runCatching { VaultData.get(host.vaultId)["hosts"].list().map { it.obj() }.firstOrNull { it.str("id") == host.id }?.let(::of) }.getOrNull() ?: host.tags
}
