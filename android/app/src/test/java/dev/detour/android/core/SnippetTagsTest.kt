package dev.detour.android.core

import dev.detour.android.keys.BarKey
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SnippetTagsTest {
    private val first = Snippet("a", "First", "", tags = listOf("api", "DB"))
    private val global = Snippet.from(mapOf("id" to "b", "name" to "Second", "command" to ""))
    private val group = SnippetGroup("personal", null, listOf(first, global))

    @Test fun oldSnippetsStayVisibleAndOneWholeTagIsEnough() {
        assertEquals(group, group.matching(setOf("db", "other")))
        assertEquals(group, group.matching(setOf("api")))
        assertEquals(listOf(global), group.matching(setOf("api-1"))?.snippets)
        assertEquals(listOf(global), group.matching(emptySet())?.snippets)
        assertNull(group.copy(snippets = listOf(first)).matching(emptySet()))
    }

    @Test fun onlySuggestWhileTypingAndStopAtFiveDifferentTags() {
        val tags = listOf(" Web-0 ", "WEB-0") + (1..500).map { "web-$it" }
        val host = Host.from(mapOf("tags" to tags), group.id)
        assertEquals(listOf("Web", "db"), HostTags.parse(" Web, web, , db "))
        assertTrue(HostTags.suggestions("api, ", 1, sequenceOf(host)).isEmpty())
        assertEquals(listOf("Web-0", "web-2", "web-3", "web-4", "web-5"), HostTags.suggestions("wEB, web-1", 0, sequenceOf(host)))
        assertEquals(listOf("web-500"), HostTags.suggestions("api, 500", 1, sequenceOf(host)))
    }

    @Test fun pinsUseTheCurrentSnippetInItsOwnVault() {
        val pin = BarKey(BarKey.Kind.Snippet, snippetId = first.id, snippetVault = group.id)
        val legacy = BarKey(BarKey.Kind.Snippet, label = first.name, value = first.command)
        val matching = listOfNotNull(group.matching(setOf("api")))
        val hidden = listOfNotNull(group.matching(emptySet()))
        assertEquals(first, legacy.snippet(matching)?.second)
        assertNull(legacy.snippet(hidden))
        assertNull(legacy.bytes())
        assertNull(pin.snippet(hidden))
        assertNull(pin.snippet(listOf(group.copy(id = "team"))))
        val renamed = first.copy(name = "Renamed")
        assertEquals(renamed, pin.snippet(listOf(group.copy(snippets = listOf(renamed))))?.second)
    }
}
