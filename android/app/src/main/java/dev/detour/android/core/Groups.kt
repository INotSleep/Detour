package dev.detour.android.core

import java.text.Collator

/** A group as the hosts screen shows it: its record if it has one, its hosts in order. */
data class ListedGroup(
    /** Tells groups apart, including a group of mine and a shared one of the same name. */
    val key: String,
    /** The group's name; "" for hosts without one. */
    val name: String,
    val record: HostGroup? = null,
    /** A group of this person's own grouping. */
    val mine: MyGroup? = null,
    val hosts: List<Host>,
    /** In the tree of groups: how many it is inside, whether there are groups inside it, and whether only those name it. */
    val depth: Int = 0,
    val inner: Boolean = false,
    val implied: Boolean = false,
) {
    /** Its own name, without those it is in. */
    val label: String get() = Groups.leaf(name)
}

/**
 * Groups of hosts in their order and moving hosts around, as the desktop app does
 * (`src/lib/groups.ts`): the same vault looks and changes the same on every device.
 */
object Groups {
    fun sharedKey(name: String) = "s:$name"
    fun mineKey(id: String) = "m:$id"

    /** The section of hosts in none of this person's groups. */
    val MINE_NONE = mineKey("none")

    private val collator = Collator.getInstance().apply { strength = Collator.SECONDARY }

    /**
     * A group and those it is in, from the nearest: a group's name is its path, `ORG 1 / Firewalls`
     * (`detour_core::groups`). Nothing for no group.
     */
    fun up(name: String): List<String> = generateSequence(name.ifEmpty { null }) { n -> n.substringBeforeLast(" / ", "").ifEmpty { null } }.toList()

    /** The group a group is in; "" at the top. */
    fun parent(name: String): String = up(name).getOrElse(1) { "" }
    /** A group's own name, without those it is in. */
    fun leaf(name: String): String = parent(name).let { if (it.isEmpty()) name else name.substring(it.length + 3) }
    fun joined(parent: String, leaf: String): String = if (parent.isEmpty()) leaf else "$parent / $leaf"
    /** Whether `name` is `group` or a group inside it. */
    fun within(name: String, group: String): Boolean = name == group || name.startsWith("$group / ")
    /** `name` after the group `from` became `to`. */
    fun rebase(name: String, from: String, to: String): String = if (within(name, from)) to + name.substring(from.length) else name
    private val slash = Regex("\\s+/(?=\\s)|\\s+/$|^/\\s+")
    /** A path as typed, tidied: no empty names in it, one space around each slash that parts them. */
    fun clean(typed: String): String = typed.split(slash).map { it.trim() }.filter { it.isNotEmpty() }.joinToString(" / ")
    /** Whether there is such a group: named, or only groups inside it are. Case aside, as people read names. */
    fun exists(names: List<String>, name: String): Boolean = names.any { within(it.lowercase(), name.lowercase()) }
    /** Whether a group can go into `parent`: not into itself, nor where there is one of its name. */
    fun canMove(names: List<String>, name: String, parent: String): Boolean = !within(parent, name) && !exists(names, joined(parent, leaf(name)))

    /**
     * The new names of the groups inside `name` when it is removed: they move one level up. One that
     * has a namesake there gets a number: joined with it, its hosts would log in the way of the other.
     */
    fun lifted(names: List<String>, name: String): Map<String, String> {
        val above = parent(name)
        val rest = names.filter { !within(it, name) }
        val moved = LinkedHashMap<String, String>()
        return names.filter { it != name && within(it, name) }.associateWith { n ->
            val child = up(n).first { parent(it) == name }
            val to = moved.getOrPut(child) {
                val at = joined(above, leaf(child))
                (sequenceOf(at) + generateSequence(2) { it + 1 }.map { "$at $it" }).first { !exists(rest + moved.values, it) }
            }
            rebase(n, child, to)
        }
    }

    /** Groups as a tree, each followed by those inside it; of one level, in the order they are listed. */
    fun tree(listed: List<ListedGroup>): List<ListedGroup> {
        val named = listed.filter { it.name.isNotEmpty() }.associateBy { it.name }
        // A group stands where it is listed; one that isn't, where the first group inside it is.
        val place = HashMap<String, Int>()
        listed.forEachIndexed { i, g -> up(g.name).forEach { n -> if (n == g.name) place[n] = i else if (n !in named) place.putIfAbsent(n, i) } }
        val inside = place.keys.groupBy { parent(it) }.mapValues { (_, l) -> l.sortedBy { place[it] } }
        val out = ArrayList<ListedGroup>()
        fun add(name: String, depth: Int) {
            val children = inside[name].orEmpty()
            val g = named[name] ?: ListedGroup("i:$name", name, hosts = emptyList())
            out += g.copy(depth = depth, inner = children.isNotEmpty(), implied = name !in named)
            children.forEach { add(it, depth + 1) }
        }
        inside[""].orEmpty().forEach { add(it, 0) }
        return out + listed.filter { it.name.isEmpty() }
    }

    fun isNoGroup(g: String) = g.isEmpty() || g == "Без группы" || g == "No group"
    private fun nameOf(h: Host) = if (isNoGroup(h.group)) "" else h.group
    private fun nameOf(h: Map<String, Any?>) = (h.str("group") ?: "").let { if (isNoGroup(it)) "" else it }

    /** Hosts by their order; those without one keep the order they come in, after the rest. */
    fun sortHosts(hosts: List<Host>): List<Host> =
        hosts.withIndex().sortedWith(compareBy<IndexedValue<Host>> { it.value.order ?: Double.POSITIVE_INFINITY }.thenBy { it.index }).map { it.value }

    /**
     * The groups of a vault in order: those with a record by their order (empty ones too, unless
     * `withEmpty` is off), then groups only hosts name, by name, then hosts without a group.
     */
    fun list(hosts: List<Host>, groups: List<HostGroup>, withEmpty: Boolean = true): List<ListedGroup> {
        val byName = LinkedHashMap<String, MutableList<Host>>()
        for (h in hosts) byName.getOrPut(nameOf(h)) { mutableListOf() }.add(h)
        val recorded = groups.sortedBy { it.order }
        val out = recorded.filter { withEmpty || byName.containsKey(it.name) }
            .map { ListedGroup(sharedKey(it.name), it.name, record = it, hosts = sortHosts(byName[it.name] ?: emptyList())) }
            .toMutableList()
        val known = recorded.map { it.name }.toSet()
        byName.keys.filter { it.isNotEmpty() && it !in known }.sortedWith(collator).forEach { out += ListedGroup(sharedKey(it), it, hosts = sortHosts(byName.getValue(it))) }
        byName[""]?.let { out += ListedGroup(sharedKey(""), "", hosts = sortHosts(it)) }
        return out
    }

    /**
     * Groups of mine in their order, then my own "No group": its hosts in my order, then hosts
     * placed nowhere yet (new ones) in the shared order. Shared groups are not mixed in.
     */
    fun listMine(hosts: List<Host>, layout: List<MyGroup>, groups: List<HostGroup>, withEmpty: Boolean = true): List<ListedGroup> {
        val byId = hosts.associateBy { it.id }
        val placed = HashSet<String>()
        fun take(ids: List<String>) = ids.mapNotNull { byId[it] }.filter { placed.add(it.id) }
        val out = ArrayList<ListedGroup>()
        for (g in layout) {
            if (g.name.isEmpty()) continue
            val list = take(g.hosts)
            if (withEmpty || list.isNotEmpty()) out += ListedGroup(mineKey(g.id), g.name, mine = g, hosts = list)
        }
        val none = layout.firstOrNull { it.name.isEmpty() }
        val ordered = take(none?.hosts ?: emptyList())
        val rest = list(hosts.filter { it.id !in placed }, groups, false).flatMap { it.hosts }
        val all = ordered + rest
        if (all.isNotEmpty()) out += ListedGroup(MINE_NONE, "", mine = none, hosts = all)
        return out
    }

    /** A grouping of mine that starts as the shared one. */
    fun layoutFrom(hosts: List<Host>, groups: List<HostGroup>): List<MyGroup> =
        list(hosts, groups, true).filter { it.name.isNotEmpty() }.map { g -> MyGroup(PersonalVault.newId(), g.name, g.hosts.map { it.id }) }

    /** A number between two places (either may be missing). */
    private fun between(a: Double?, b: Double?): Double = when {
        a == null && b == null -> 1.0
        a == null -> b!! - 1
        b == null -> a + 1
        else -> (a + b) / 2
    }

    /**
     * Moving a host into `group` before `before` (or last): the hosts whose group or place change,
     * by id. Hosts of that group without a place get one first, in the order they are shown, so
     * the move lands where it was dropped.
     */
    fun moved(hosts: List<Host>, hostId: String, group: String, before: String?): Map<String, Pair<String, Double>> {
        val target = sortHosts(hosts.filter { it.id != hostId && nameOf(it) == group })
        val places = HashMap<String, Double>()
        if (target.any { it.order == null }) target.forEachIndexed { i, h -> places[h.id] = (i + 1).toDouble() }
        fun placeOf(h: Host) = places[h.id] ?: h.order
        val at = if (before != null) target.indexOfFirst { it.id == before } else target.size
        val i = if (at < 0) target.size else at
        val order = between(if (i > 0) placeOf(target[i - 1]) else null, if (i < target.size) placeOf(target[i]) else null)
        return places.mapValues { group to it.value } + (hostId to (group to order))
    }

    /** The hosts with `moved`'s changes, to show them at once. */
    fun applied(hosts: List<Host>, changes: Map<String, Pair<String, Double>>) =
        hosts.map { h -> changes[h.id]?.let { (g, o) -> h.copy(group = g, order = o) } ?: h }

    /** Saves `moved`'s changes in a vault's data. */
    suspend fun moveHosts(vault: String, changes: Map<String, Pair<String, Double>>) = VaultData.edit(vault) { v ->
        v["hosts"] = v["hosts"].list().map { h ->
            h.obj().toMutableMap().also { m -> changes[m.str("id")]?.let { (g, o) -> m["group"] = g; m["order"] = o } }
        }
    }

    /** Records for every group shown, so each has a place to keep. */
    private fun withRecords(v: MutableMap<String, Any?>): MutableList<MutableMap<String, Any?>> {
        val groups = v["groups"].list().map { it.obj().toMutableMap() }.toMutableList()
        val known = groups.map { it.str("name") }.toSet()
        val missing = v["hosts"].list().map { nameOf(it.obj()) }.filter { it.isNotEmpty() && it !in known }.distinct().sortedWith(collator)
        var last = groups.maxOfOrNull { it.double("order") ?: 0.0 }?.coerceAtLeast(0.0) ?: 0.0
        for (name in missing) groups += mutableMapOf("id" to PersonalVault.newId(), "name" to name, "order" to ++last)
        return groups
    }

    private fun names(v: Map<String, Any?>): List<String> =
        (v["groups"].list().map { it.obj().str("name") ?: "" } + v["hosts"].list().map { nameOf(it.obj()) }).filter { it.isNotEmpty() }.distinct()

    /** Gives a vault's groups other names: their records and their hosts. */
    private fun rename(v: MutableMap<String, Any?>, to: (String) -> String) {
        v["groups"] = v["groups"].list().map { g -> g.obj().toMutableMap().also { it["name"] = to(it.str("name") ?: "") } }
        v["hosts"] = v["hosts"].list().map { h -> h.obj().toMutableMap().also { m -> nameOf(m).takeIf { it.isNotEmpty() && to(it) != it }?.let { m["group"] = to(it) } } }
    }

    /**
     * A new group, last; one that only groups inside it named gets a record where it stands, and
     * one that has a record keeps it.
     */
    suspend fun addGroup(vault: String, name: String) = VaultData.edit(vault) { v ->
        val groups = withRecords(v)
        if (groups.none { it.str("name") == name }) {
            val sorted = groups.sortedBy { it.double("order") ?: 0.0 }
            val at = sorted.indexOfFirst { within(it.str("name") ?: "", name) }
            val order = if (at < 0) between(sorted.lastOrNull()?.double("order"), null) else between(sorted.getOrNull(at - 1)?.double("order"), sorted[at].double("order"))
            groups += mutableMapOf("id" to PersonalVault.newId(), "name" to name, "order" to order)
        }
        v["groups"] = groups
    }

    /** A change of the groups, to be taken back: what each group and host was, and what it became. */
    class Undo(
        private val groups: List<Map<String, Any?>>, private val hosts: Map<String, String>,
        private val groupsAfter: Map<String, Map<String, Any?>>, private val hostsAfter: Map<String, String>,
    ) {
        /** What still is as the change left it goes to what it was; what changed since stays. */
        fun apply(v: MutableMap<String, Any?>) {
            val was = groups.associateBy { it.str("id") }
            val now = v["groups"].list().map { it.obj() }
            val back = now.map { g ->
                val (b, a) = (was[g.str("id")] ?: return@map g) to (groupsAfter[g.str("id")] ?: return@map g)
                g.toMutableMap().also { m -> for (f in listOf("name", "order")) if (a[f] != b[f] && m[f] == a[f]) m[f] = b[f] }
            }
            val here = now.map { it.str("id") }.toSet()
            v["groups"] = back + groups.filter { it.str("id") !in groupsAfter && it.str("id") !in here }
            v["hosts"] = v["hosts"].list().map { h ->
                h.obj().toMutableMap().also { m ->
                    val id = m.str("id") ?: ""
                    val (b, a) = hosts[id] to hostsAfter[id]
                    if (b != null && a != null && b != a && nameOf(m) == a) m["group"] = b
                }
            }
        }
    }

    private suspend fun change(vault: String, edit: (MutableMap<String, Any?>) -> Unit): Undo {
        var undo: Undo? = null
        VaultData.edit(vault) { v ->
            fun groups() = v["groups"].list().map { it.obj().toMap() }
            fun hosts() = v["hosts"].list().associate { (it.obj().str("id") ?: "") to nameOf(it.obj()) }
            val (g, h) = groups() to hosts()
            edit(v)
            undo = Undo(g, h, groups().associateBy { it.str("id") ?: "" }, hosts())
        }
        return undo!!
    }

    suspend fun undo(vault: String, undo: Undo) = VaultData.edit(vault) { undo.apply(it) }

    /** Renames a group (its whole path), with the groups inside it and the hosts of all of them. */
    suspend fun renameGroup(vault: String, from: String, to: String) = change(vault) { v -> rename(v) { rebase(it, from, to) } }

    /** Moves a group, with those inside it, into another (`parent`; "": to the top), last there. */
    suspend fun moveGroup(vault: String, name: String, parent: String) = change(vault) { v ->
        val to = joined(parent, leaf(name))
        v["groups"] = withRecords(v)
        rename(v) { rebase(it, name, to) }
        val sorted = v["groups"].list().map { it.obj() }.sortedBy { it.double("order") ?: 0.0 }
        val (branch, rest) = sorted.partition { within(it.str("name") ?: "", to) }
        val at = if (parent.isEmpty()) rest.size else (rest.indexOfLast { within(it.str("name") ?: "", parent) } + 1).let { if (it == 0) rest.size else it }
        // Next to each other between the two: an older version lists them all in one row.
        val hi = rest.getOrNull(at)?.double("order")
        val lo = rest.getOrNull(at - 1)?.double("order") ?: ((hi ?: (branch.size + 1.0)) - branch.size - 1)
        val step = if (hi == null) 1.0 else (hi - lo) / (branch.size + 1)
        val places = branch.mapIndexed { i, g -> g.str("id") to lo + step * (i + 1) }.toMap()
        v["groups"] = v["groups"].list().map { g -> g.obj().toMutableMap().also { m -> places[m.str("id")]?.let { m["order"] = it } } }
    }

    /** Removes a group: its hosts and the groups inside it move one level up. */
    suspend fun removeGroup(vault: String, name: String) = change(vault) { v ->
        val lift = lifted(names(v), name)
        v["groups"] = v["groups"].list().filter { it.obj().str("name") != name }
        rename(v) { if (it == name) parent(name) else lift[it] ?: it }
    }

    // This person's own grouping of a team's hosts

    suspend fun saveLayout(team: String, layout: List<MyGroup>) {
        Core.call("layout_set", mapOf("id" to team, "layout" to mapOf("groups" to layout.map { it.json })))
    }

    /** Moves a host into a group of mine, or into my "No group", before `before` (or last). */
    fun mineMoveHost(layout: List<MyGroup>, listed: List<ListedGroup>, hostId: String, key: String, before: String?): List<MyGroup> {
        val groups = layout.map { g -> g.copy(hosts = g.hosts.filter { it != hostId }) }.toMutableList()
        var i = groups.indexOfFirst { it.name.isNotEmpty() && mineKey(it.id) == key }
        if (key == MINE_NONE) {
            // The whole section keeps the order shown, so the host lands where it was dropped.
            val shown = (listed.firstOrNull { it.key == MINE_NONE }?.hosts ?: emptyList()).map { it.id }.filter { it != hostId }
            i = groups.indexOfFirst { it.name.isEmpty() }
            if (i >= 0) groups[i] = groups[i].copy(hosts = shown) else { groups += MyGroup(PersonalVault.newId(), "", shown); i = groups.lastIndex }
        }
        if (i < 0) return layout
        val hosts = groups[i].hosts.toMutableList()
        val at = before?.let { hosts.indexOf(it) } ?: -1
        hosts.add(if (at < 0) hosts.size else at, hostId)
        groups[i] = groups[i].copy(hosts = hosts)
        return groups
    }

    fun mineAdd(layout: List<MyGroup>, name: String) = layout + MyGroup(PersonalVault.newId(), name, emptyList())

    private fun mineNames(layout: List<MyGroup>) = layout.map { it.name }.filter { it.isNotEmpty() }

    /** My grouping with a group of its own where only a path named it, and that group. */
    fun mineReal(layout: List<MyGroup>, name: String): Pair<List<MyGroup>, MyGroup> {
        layout.firstOrNull { it.name == name }?.let { return layout to it }
        val g = MyGroup(PersonalVault.newId(), name, emptyList())
        val at = layout.indexOfFirst { within(it.name, name) }.let { if (it < 0) layout.size else it }
        return layout.toMutableList().also { it.add(at, g) } to g
    }

    /** Renames a group of mine (its whole path), with those inside it. */
    fun mineRename(layout: List<MyGroup>, from: String, to: String) = layout.map { if (it.name.isEmpty()) it else it.copy(name = rebase(it.name, from, to)) }

    /** Moves a group of mine, with those inside it, into another (`parent`; "": to the top), last there. */
    fun mineMove(layout: List<MyGroup>, name: String, parent: String): List<MyGroup> {
        val to = joined(parent, leaf(name))
        val (branch, rest) = mineRename(layout, name, to).partition { it.name.isNotEmpty() && within(it.name, to) }
        val last = if (parent.isEmpty()) -1 else rest.indexOfLast { it.name.isNotEmpty() && within(it.name, parent) }
        val at = if (last >= 0) last + 1 else rest.indexOfFirst { it.name.isEmpty() }.let { if (it < 0) rest.size else it }
        return rest.take(at) + branch + rest.drop(at)
    }

    /** Removes a group of mine: its hosts and the groups inside it move one level up, from the top to "No group". */
    fun mineRemove(layout: List<MyGroup>, name: String): List<MyGroup> {
        val lift = lifted(mineNames(layout), name)
        val hosts = layout.filter { it.name == name }.flatMap { it.hosts }
        val rest = layout.filter { it.name != name }.map { it.copy(name = lift[it.name] ?: it.name) }
        val above = parent(name)
        if (above.isEmpty() || hosts.isEmpty()) return rest
        val (real, into) = mineReal(rest, above)
        return real.map { if (it.id == into.id) it.copy(hosts = it.hosts + hosts) else it }
    }
}
