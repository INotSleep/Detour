package dev.detour.android.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.History
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.detour.android.AppModel
import dev.detour.android.core.Core
import dev.detour.android.core.Json
import dev.detour.android.core.bool
import dev.detour.android.core.coreErrorText
import dev.detour.android.core.double
import dev.detour.android.core.list
import dev.detour.android.core.obj
import dev.detour.android.core.str
import dev.detour.android.core.t
import kotlinx.coroutines.launch

// A team's history (`team_log`, `team_deleted`), one record's versions (`team_history`) and going
// back (`team_rollback_plan`, `team_rollback`), as the desktop's History tab and dialog show them.
// iOS's TeamHistory.swift is the same screen.

/** One thing an entry of a team's logs changed (detour_core::team::history::ChangeView). */
data class HistoryChange(
    val kind: String,
    val coll: String?,
    val record: String?,
    val name: String,
    /** Fields set and their new values. */
    val fields: Map<String, Any?>,
    /** Secret fields set: named, never shown. */
    val secrets: List<String>,
    val member: String?,
    val level: String?,
    /** Written but not accepted: it changed nothing, and its values are not given. */
    val rejected: Boolean,
) {
    companion object {
        fun from(m: Map<String, Any?>) = HistoryChange(
            m.str("kind") ?: "", m.str("coll"), m.str("record"), m.str("name") ?: "", m["fields"].obj(),
            m["secrets"].list().mapNotNull { it as? String }, m.str("member"), m.str("level"), m.bool("rejected") ?: false,
        )
    }
}

/** An entry of a team's logs (detour_core::team::history::LogEntryView). */
data class HistoryEntry(
    val entry: String,
    val at: Double,
    val authorName: String,
    val isYou: Boolean,
    val device: String,
    val thisDevice: Boolean,
    val changes: List<HistoryChange>,
) {
    /** Changes records in a way undoing it can take back. */
    val undoable get() = changes.any { it.record != null && it.kind != "access" && !it.rejected }

    companion object {
        fun from(m: Map<String, Any?>) = HistoryEntry(
            m.str("entry") ?: "", m.double("at") ?: 0.0, m.str("authorName") ?: "", m.bool("isYou") ?: false,
            m.str("device") ?: "", m.bool("thisDevice") ?: false, m["changes"].list().map { HistoryChange.from(it.obj()) },
        )

        fun list(v: Any?) = v.list().map { from(it.obj()) }
    }
}

/** A record deleted now, with who deleted it and when. */
data class DeletedRecord(val record: String, val coll: String, val name: String, val at: Double, val authorName: String, val isYou: Boolean) {
    companion object {
        fun from(m: Map<String, Any?>) = DeletedRecord(
            m.str("record") ?: "", m.str("coll") ?: "", m.str("name") ?: "", m.double("at") ?: 0.0, m.str("authorName") ?: "", m.bool("isYou") ?: false,
        )
    }
}

/** One record going back, as `team_rollback_plan` says. `action`: `restore`, `remove` or `change`. */
data class PlanItem(val record: String, val coll: String, val name: String, val action: String, val fields: List<Field>, val allowed: Boolean) {
    data class Field(val field: String, val secret: Boolean, val from: Any?, val to: Any?)

    companion object {
        fun from(m: Map<String, Any?>) = PlanItem(
            m.str("record") ?: "", m.str("coll") ?: "", m.str("name") ?: "", m.str("action") ?: "change",
            m["fields"].list().map { it.obj() }.map { Field(it.str("field") ?: "", it.bool("secret") ?: false, it["from"], it["to"]) },
            m.bool("allowed") ?: false,
        )
    }
}

/** What to go back to (detour_core::team::history::Rollback), and the title of what shows it. */
data class RollbackTarget(val to: Map<String, Any?>, val title: String)

/** A team's changes in words, as the desktop says them. */
object HistoryText {
    /** Fields that are bookkeeping, or follow from another field shown, not something a person set. */
    val hidden = setOf("order", "forwardAgent", "createdAt", "publicKey", "hasPassphrase", "bits")

    fun coll(c: String?) = when (c) {
        "host" -> t("Host")
        "key" -> t("Key")
        "snippet" -> t("Snippet")
        "tunnel" -> t("Tunnel")
        "proxy" -> t("Proxy")
        "group" -> t("Group")
        else -> ""
    }

    fun record(c: String?, name: String) = t("%@ \"%@\"", coll(c), name)

    fun change(c: HistoryChange): String {
        val what = coll(c.coll)
        val name = c.name
        return when (c.kind) {
            "created" -> t("%@ \"%@\" added", what, name)
            "changed" -> t("%@ \"%@\" changed", what, name)
            "deleted" -> t("%@ \"%@\" deleted", what, name)
            "restored" -> t("%@ \"%@\" restored", what, name)
            "teamCreated" -> t("Team created")
            "teamRenamed" -> t("Team renamed to \"%@\"", name)
            "memberAdded" -> t("%@ added to the team", name)
            "memberChanged" -> t("%@: role changed", name)
            "memberRemoved" -> t("%@ removed from the team", name)
            "access" -> {
                val member = c.member ?: ""
                when (c.level) {
                    "view" -> t("%@: view · \"%@\"", member, name)
                    "secret" -> t("%@: secret · \"%@\"", member, name)
                    "edit" -> t("%@: edit · \"%@\"", member, name)
                    else -> t("%@: none · \"%@\"", member, name)
                }
            }
            else -> name
        }
    }

    fun label(field: String) = when (field) {
        "label", "name" -> t("Name")
        "address" -> t("Address")
        "port", "bindPort" -> t("Port")
        "user" -> t("User")
        "group" -> t("Group")
        "tags" -> t("Tags")
        "auth" -> t("Auth")
        "password" -> t("Password")
        "command" -> t("Command")
        "target" -> t("Target")
        "viaHostId", "jumpHostId" -> t("Via host")
        "proxyId", "proxy" -> t("Proxy")
        "oldAlgorithms" -> t("Old encryption")
        "kind", "algorithm" -> t("Type")
        "passphrase" -> t("Passphrase")
        "fingerprint" -> t("Fingerprint")
        "privateKey" -> t("Private key")
        else -> field
    }

    /** A field's value in words: a tunnel's host by its name, its type, a key's type. */
    fun value(coll: String?, field: String, v: Any?, fields: Map<String, Any?> = emptyMap(), hosts: Map<String, String>): String {
        if (coll == "tunnel" && field == "kind" && v is String) {
            when (v) {
                "local" -> return t("Open a server port here")
                "remote" -> return t("Expose my port on the server")
                "dynamic" -> return t("Proxy through the server")
            }
        }
        if (coll == "tunnel" && field == "viaHostId" && v is String) return hosts[v] ?: "?"
        // A group's or a host's jump host by its name.
        if (field == "jumpHostId" && v is String) return hosts[v] ?: "?"
        if (field == "proxy" && v is Map<*, *> && v["type"] == "jump") return (v["hostId"] as? String)?.let { hosts[it] } ?: "?"
        // A host's login by the words its editor uses, not the stored type.
        if (field == "auth" && v is Map<*, *>) {
            when (v["type"]) {
                "password" -> return t("Password")
                "key" -> return t("Key")
                "agent" -> return "ssh-agent"
            }
        }
        if (coll == "key" && field == "algorithm" && v is String) {
            return when (v) {
                "ed25519" -> "Ed25519"
                "ecdsa" -> "ECDSA"
                "rsa" -> (fields["bits"] as? Number)?.let { "RSA ${it.toInt()}" } ?: "RSA"
                else -> v
            }
        }
        return show(v)
    }

    fun show(v: Any?): String {
        val empty = t("empty")
        return when (v) {
            null -> empty
            is String -> v.ifEmpty { empty }
            is List<*> -> if (v.isEmpty()) empty else v.joinToString(", ") { show(it) }
            is Map<*, *> -> v["type"]?.toString() ?: Json.stringify(v)
            is Double -> if (v % 1.0 == 0.0) v.toLong().toString() else v.toString()
            else -> v.toString()
        }
    }

    private fun isEmpty(v: Any?) = v == null || v == "" || v == false || (v is List<*> && v.isEmpty())

    /** What a change set: "Address: 10.0.0.2 · Password: changed". */
    fun fields(c: HistoryChange, hosts: Map<String, String>): String? {
        val shown = c.fields.filter { (k, v) -> k !in hidden && !(c.kind == "created" && (k == "label" || k == "name" || isEmpty(v))) }
        val parts = shown.keys.sorted().map { "${label(it)}: ${value(c.coll, it, shown[it], c.fields, hosts)}" } +
            c.secrets.map { "${label(it)}: ${t("changed")}" }
        return parts.takeIf { it.isNotEmpty() }?.joinToString(" · ")
    }

    fun who(name: String, you: Boolean) = if (you) t("You") else name

    fun who(e: HistoryEntry): String {
        val device = if (e.thisDevice) t("this device") else t("device %@", e.device.take(8))
        return "${who(e.authorName, e.isYou)} · $device · ${ago(e.at)}"
    }
}

/** Host names of a vault, for tunnels' hosts. */
private fun hostNames(vault: String): Map<String, String> =
    AppModel.sections.flatMap { it.hosts }.filter { it.vaultId == vault }.associate { it.id to it.label }

/** An entry's changes, what they set, and who wrote it where and when. */
@Composable
private fun androidx.compose.foundation.layout.RowScope.EntryText(entry: HistoryEntry, hosts: Map<String, String>, fields: (HistoryChange) -> Boolean) {
    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
        for (c in entry.changes) {
            if (c.rejected) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(HistoryText.change(c), color = colors.secondary, fontSize = 15.sp, modifier = Modifier.weight(1f, fill = false))
                    Spacer(Modifier.width(6.dp))
                    Text(t("Rejected"), color = colors.orange, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
                }
            } else {
                Text(HistoryText.change(c), color = colors.label, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                if (fields(c)) HistoryText.fields(c, hosts)?.let {
                    Text(it, color = colors.secondary, fontSize = 12.sp, fontFamily = FontFamily.Monospace, maxLines = 4)
                }
            }
        }
        Text(HistoryText.who(entry), color = colors.secondary, fontSize = 12.sp)
    }
}

/** A team's History: deleted records to bring back, and every change, newest first, with ways to go back. */
@Composable
fun TeamHistoryPage(vault: String, back: String, close: () -> Unit) {
    var entries by remember { mutableStateOf<List<HistoryEntry>?>(null) }
    var deleted by remember { mutableStateOf<List<DeletedRecord>>(emptyList()) }
    var shown by remember { mutableIntStateOf(40) }
    var restoring by remember { mutableStateOf<String?>(null) }
    var target by remember { mutableStateOf<RollbackTarget?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    val haptic = LocalHapticFeedback.current
    val hosts = hostNames(vault)

    suspend fun load() {
        try {
            val log = HistoryEntry.list(Core.call("team_log", mapOf("id" to vault)))
            val gone = Core.call("team_deleted", mapOf("id" to vault)).list().map { DeletedRecord.from(it.obj()) }
            entries = log.reversed()
            deleted = gone
            error = null
        } catch (e: Exception) {
            error = coreErrorText(e)
            if (entries == null) entries = emptyList()
        }
    }

    fun restore(d: DeletedRecord) = scope.launch {
        restoring = d.record
        try {
            Core.call("team_rollback", mapOf("id" to vault, "to" to mapOf("kind" to "restore", "record" to d.record)))
            haptic.performHapticFeedback(HapticFeedbackType.Confirm)
            AppModel.reload()
            load()
        } catch (e: Exception) {
            error = coreErrorText(e)
        }
        restoring = null
    }

    // Again when the team's entries change, here or on another device.
    LaunchedEffect(vault, AppModel.teamsVersion) { load() }
    // Screenshots (debug builds): what going back a few changes would do.
    if (dev.detour.android.Shots.at("team-rollback")) LaunchedEffect(entries != null) {
        val list = entries ?: return@LaunchedEffect
        list.getOrNull(minOf(4, list.lastIndex))?.let { e -> target = RollbackTarget(mapOf("kind" to "at", "at" to e.at.toLong()), t("Go back")) }
    }

    PushedPage(t("History"), back, close, refresh = { load() }) {
        val list = entries
        if (list == null) {
            item { Box(Modifier.fillMaxWidth().padding(top = 160.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(color = colors.secondary) } }
            return@PushedPage
        }
        if (list.isEmpty() && deleted.isEmpty() && error == null) {
            item { EmptyState(Icons.Outlined.History, t("Nothing yet")) }
        }
        if (deleted.isNotEmpty()) {
            section(t("Deleted"), key = "deleted") {
                deleted.forEachIndexed { i, d ->
                    Cell(last = i == deleted.lastIndex) {
                        CellText(HistoryText.record(d.coll, d.name), "${HistoryText.who(d.authorName, d.isYou)} · ${ago(d.at)}")
                        Spacer(Modifier.width(8.dp))
                        if (restoring == d.record) CircularProgressIndicator(Modifier.size(18.dp), color = colors.secondary, strokeWidth = 2.dp)
                        else BarButton(t("Restore"), enabled = restoring == null) { restore(d) }
                    }
                }
            }
        }
        if (list.isNotEmpty()) {
            section(key = "log") {
                val page = list.take(shown)
                page.forEachIndexed { i, e -> androidx.compose.runtime.key(e.entry) {
                    var menu by remember { mutableStateOf(false) }
                    Box {
                        Cell(last = i == page.lastIndex && list.size <= shown, onClick = { menu = true }) { EntryText(e, hosts) { it.kind == "changed" } }
                        DropdownMenu(menu, { menu = false }) {
                            if (e.undoable) {
                                DropdownMenuItem({ Text(t("Undo this change")) }, { menu = false; target = RollbackTarget(mapOf("kind" to "undo", "entry" to e.entry), t("Undo change")) }, leadingIcon = menuIcon("Undo this change"))
                            }
                            DropdownMenuItem({ Text(t("Go back to this point")) }, { menu = false; target = RollbackTarget(mapOf("kind" to "at", "at" to e.at.toLong()), t("Go back")) }, leadingIcon = menuIcon("Go back to this point"))
                            DropdownMenuItem(
                                { Text(t("Undo this device from here")) },
                                { menu = false; target = RollbackTarget(mapOf("kind" to "without", "device" to e.device, "after" to e.at.toLong() - 1), t("Undo device changes")) },
                                leadingIcon = menuIcon("Undo this device from here"),
                            )
                        }
                    }
                } }
                if (list.size > shown) ButtonCell(t("Show more"), last = true) { shown += 40 }
            }
        }
        errorItem(error)
    }
    target?.let { tg -> RollbackPlanSheet(vault, tg, done = { load() }) { target = null } }
}

/** Every version of one record of a team; each one can come back. */
@Composable
fun RecordHistorySheet(vault: String, record: String, name: String, close: () -> Unit) {
    var versions by remember { mutableStateOf<List<HistoryEntry>?>(null) }
    var target by remember { mutableStateOf<RollbackTarget?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    val hosts = hostNames(vault)

    suspend fun load() {
        try {
            versions = HistoryEntry.list(Core.call("team_history", mapOf("id" to vault, "record" to record))).reversed()
            error = null
        } catch (e: Exception) {
            error = coreErrorText(e)
        }
    }

    LaunchedEffect(vault, record) { load() }

    Sheet(close) {
        SheetBar(t("History · %@", name), right = { BarButton(t("Done"), bold = true, onClick = close) })
        LazyColumn(Modifier.fillMaxSize()) {
            val list = versions
            if (list == null && error == null) {
                item { Box(Modifier.fillMaxWidth().padding(top = 160.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(color = colors.secondary) } }
            }
            if (!list.isNullOrEmpty()) {
                // The newest version that counted; later entries that were not accepted changed nothing.
                val current = list.indexOfFirst { e -> e.changes.any { !it.rejected } }
                section(key = "versions") {
                    list.forEachIndexed { i, e -> androidx.compose.runtime.key(e.entry) {
                        val text: @Composable androidx.compose.foundation.layout.RowScope.() -> Unit = { EntryText(e, hosts) { it.kind == "changed" || it.kind == "created" } }
                        when {
                            e.changes.all { it.rejected } -> Cell(last = i == list.lastIndex, content = text)
                            i == current -> Cell(last = i == list.lastIndex) {
                                text()
                                Spacer(Modifier.width(8.dp))
                                Text(t("Current"), color = colors.secondary, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
                            }
                            else -> {
                                // Screenshots (debug builds): the version before the current one, with its menu open.
                                var menu by remember { mutableStateOf(dev.detour.android.Shots.at("team-record") && i == current + 1) }
                                Box {
                                    Cell(last = i == list.lastIndex, onClick = { menu = true }, content = text)
                                    DropdownMenu(menu, { menu = false }) {
                                        DropdownMenuItem(
                                            { Text(t("Restore this version")) },
                                            { menu = false; target = RollbackTarget(mapOf("kind" to "record", "record" to record, "entry" to e.entry), t("Restore version")) },
                                            leadingIcon = menuIcon("Restore this version"),
                                        )
                                    }
                                }
                            }
                        }
                    } }
                }
            }
            errorItem(error)
            item { Spacer(Modifier.height(40.dp)) }
        }
    }
    target?.let { tg -> RollbackPlanSheet(vault, tg, done = { load() }) { target = null } }
}

/** What going back would change, and going back. */
@Composable
fun RollbackPlanSheet(vault: String, target: RollbackTarget, done: suspend () -> Unit, close: () -> Unit) {
    var items by remember { mutableStateOf<List<PlanItem>?>(null) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    val haptic = LocalHapticFeedback.current
    val hosts = hostNames(vault)
    val allowed = items?.count { it.allowed } ?: 0

    LaunchedEffect(target) {
        try {
            items = Core.call("team_rollback_plan", mapOf("id" to vault, "to" to target.to)).obj()["items"].list().map { PlanItem.from(it.obj()) }
        } catch (e: Exception) {
            error = coreErrorText(e)
        }
    }

    fun apply() {
        if (busy || allowed == 0) return
        busy = true
        scope.launch {
            try {
                Core.call("team_rollback", mapOf("id" to vault, "to" to target.to))
                haptic.performHapticFeedback(HapticFeedbackType.Confirm)
                AppModel.reload()
                done()
                close()
            } catch (e: Exception) {
                error = coreErrorText(e)
                busy = false
            }
        }
    }

    Sheet(close) {
        SheetBar(
            target.title,
            left = { BarButton(t("Cancel"), onClick = close) },
            right = {
                if (busy) CircularProgressIndicator(Modifier.size(22.dp), color = colors.accent)
                else BarButton(t("Go back"), bold = true, enabled = allowed > 0) { apply() }
            },
        )
        LazyColumn(Modifier.fillMaxSize()) {
            val list = items
            if (list == null && error == null) {
                item { Box(Modifier.fillMaxWidth().padding(top = 160.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(color = colors.secondary) } }
            }
            if (list != null && list.isEmpty()) {
                section(key = "nothing") { Cell(last = true) { Text(t("Nothing to change"), color = colors.secondary, fontSize = 17.sp) } }
            }
            list?.forEach { i -> planItem(i, hosts) }
            errorItem(error)
            item { Spacer(Modifier.height(40.dp)) }
        }
    }
}

private fun LazyListScope.planItem(i: PlanItem, hosts: Map<String, String>) {
    section(key = i.record) {
        val fields = if (i.action == "remove") emptyList() else i.fields.filter { it.field !in HistoryText.hidden }
        val rows = 1 + (if (i.action != "change") 1 else 0) + fields.size + (if (!i.allowed) 1 else 0)
        var n = 0
        fun last() = ++n == rows
        Cell(last = last()) { Text(HistoryText.record(i.coll, i.name), color = colors.label, fontSize = 17.sp, fontWeight = FontWeight.Medium) }
        if (i.action == "restore") Cell(last = last()) { Text(t("Comes back"), color = colors.green, fontSize = 17.sp) }
        if (i.action == "remove") Cell(last = last()) { Text(t("Gets deleted"), color = colors.red, fontSize = 17.sp) }
        for (f in fields) {
            Cell(last = last()) {
                Text(HistoryText.label(f.field), color = colors.label, fontSize = 17.sp)
                Spacer(Modifier.width(12.dp))
                if (f.secret) {
                    Text(t("changed"), color = colors.secondary, fontSize = 17.sp, modifier = Modifier.weight(1f), textAlign = TextAlign.End)
                } else {
                    Column(Modifier.weight(1f), horizontalAlignment = Alignment.End) {
                        Text(HistoryText.value(i.coll, f.field, f.from, hosts = hosts), color = colors.secondary, fontSize = 15.sp, fontFamily = FontFamily.Monospace, textDecoration = TextDecoration.LineThrough, textAlign = TextAlign.End)
                        Text(HistoryText.value(i.coll, f.field, f.to, hosts = hosts), color = colors.label, fontSize = 15.sp, fontFamily = FontFamily.Monospace, textAlign = TextAlign.End)
                    }
                }
            }
        }
        if (!i.allowed) Cell(last = last()) { Text(t("No edit access: stays as it is"), color = colors.orange, fontSize = 13.sp) }
    }
}
