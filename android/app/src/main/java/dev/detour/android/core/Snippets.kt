package dev.detour.android.core

/**
 * A command kept to run again. `byAgent`: the AI agent that last made or changed it, until a
 * person changes it or says to run it.
 */
data class Snippet(val id: String, val name: String, val command: String, val byAgent: String? = null, val tags: List<String> = emptyList()) {
    companion object {
        fun from(m: Map<String, Any?>) = Snippet(
            m.str("id") ?: "", m.str("name") ?: "", m.str("command") ?: "", m["byAgent"]?.obj()?.str("agent"),
            m["tags"].list().filterIsInstance<String>(),
        )
    }
}

/** A snippet an agent changed, before the person first runs it: who changed it, and the yes. */
object SnippetMark {
    /** The agent, while the person hasn't said yes to what it wrote; null otherwise. */
    suspend fun agent(s: Snippet, vault: String): String? {
        if (s.byAgent == null) return null
        return runCatching { Core.call("snippet_mark", mapOf("vaultId" to vault, "id" to s.id))?.obj()?.str("agent") }.getOrElse { s.byAgent }
    }

    suspend fun seen(s: Snippet, vault: String) {
        runCatching { Core.call("snippet_ack", mapOf("vaultId" to vault, "id" to s.id)) }
    }
}

/** Snippets of one vault: the personal one (no name) or a team's. */
data class SnippetGroup(val id: String, val name: String?, val snippets: List<Snippet>) {
    fun matching(hostTags: Set<String>): SnippetGroup? {
        val matches = snippets.filter { s -> s.tags.isEmpty() || s.tags.any { it.trim().lowercase() in hostTags } }
        return if (matches.isEmpty()) null else copy(snippets = matches)
    }

    companion object {
        fun from(id: String, name: String?, data: Map<String, Any?>): SnippetGroup? {
            val snippets = data["snippets"].list().map { Snippet.from(it.obj()) }
            return if (snippets.isEmpty()) null else SnippetGroup(id, name, snippets)
        }
    }
}

/** Tags are comma-separated in both editors. Keep the spelling of the first occurrence. */
object HostTags {
    fun parse(text: String): List<String> = text.split(',').map { it.trim() }.filter { it.isNotEmpty() }.distinctBy { it.lowercase() }

    fun suggestions(text: String, index: Int, hosts: Sequence<Host>): List<String> {
        val query = text.split(',').getOrNull(index)?.trim()?.lowercase().orEmpty()
        if (query.isEmpty()) return emptyList()
        val seen = parse(text).mapTo(mutableSetOf()) { it.lowercase() }
        return hosts.flatMap { it.tags.asSequence() }.map { it.trim() }.filter { tag ->
            val key = tag.lowercase()
            query in key && seen.add(key)
        }.take(5).toList()
    }
}
