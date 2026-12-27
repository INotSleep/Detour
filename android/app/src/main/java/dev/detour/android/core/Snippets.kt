package dev.detour.android.core

/**
 * A command kept to run again. `byAgent`: the AI agent that last made or changed it, until a
 * person changes it or says to run it. `tags`: the hosts it is for, those with one of them; none is
 * for every host.
 */
data class Snippet(val id: String, val name: String, val command: String, val byAgent: String? = null, val tags: List<String> = emptyList()) {
    fun isFor(hostTags: List<String>) = tags.isEmpty() || tags.any { Tags.has(hostTags, it) }

    companion object {
        fun from(m: Map<String, Any?>) = Snippet(m.str("id") ?: "", m.str("name") ?: "", m.str("command") ?: "", m["byAgent"]?.obj()?.str("agent"), Tags.of(m))
    }
}

/** A snippet an agent changed, before the person first runs it: who changed it, and the yes. */
object SnippetMark {
    /** The agent, while the person hasn't said yes to what it wrote; null otherwise. */
    suspend fun agent(s: Snippet, vault: String): String? {
        if (s.byAgent == null) return null
        return runCatching { Core.call("snippet_mark", mapOf("vaultId" to vault, "id" to s.id))?.obj()?.str("agent") }.getOrNull()
    }

    suspend fun seen(s: Snippet, vault: String) {
        runCatching { Core.call("snippet_ack", mapOf("vaultId" to vault, "id" to s.id)) }
    }
}

/** Snippets of one vault: the personal one (no name) or a team's. */
data class SnippetGroup(val id: String, val name: String?, val snippets: List<Snippet>) {
    /** Those for a host with these tags; null when there are none. */
    fun forHost(tags: List<String>): SnippetGroup? = copy(snippets = snippets.filter { it.isFor(tags) }).takeIf { it.snippets.isNotEmpty() }

    companion object {
        /** The personal vault's snippets, if it has any, then each team's that has some. */
        suspend fun load(): List<SnippetGroup> {
            val mine = personal()
            return (if (mine.isEmpty()) emptyList() else listOf(SnippetGroup("personal", null, mine))) + teams()
        }

        /** The personal vault's snippets; none when it can't be read. */
        suspend fun personal(): List<Snippet> =
            runCatching { Core.call("vault_get").obj()["snippets"].list().map { Snippet.from(it.obj()) } }.getOrDefault(emptyList())

        /** The teams that have snippets, each with its own. */
        suspend fun teams(): List<SnippetGroup> =
            runCatching { Core.call("teams_list").list() }.getOrDefault(emptyList()).mapNotNull { t ->
                val view = t.obj()["view"]?.obj() ?: return@mapNotNull null
                val id = view.str("id") ?: return@mapNotNull null
                val snippets = view["data"].obj()["snippets"].list().map { Snippet.from(it.obj()) }
                if (snippets.isEmpty()) null else SnippetGroup(id, view.str("name") ?: "", snippets)
            }
    }
}
