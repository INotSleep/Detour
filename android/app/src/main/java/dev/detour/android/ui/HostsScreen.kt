package dev.detour.android.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.CreateNewFolder
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Dns
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.MoreHoriz
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.detour.android.AppModel
import dev.detour.android.core.Groups
import dev.detour.android.core.Host
import dev.detour.android.core.ListedGroup
import dev.detour.android.core.PendingTeam
import dev.detour.android.core.VaultData
import dev.detour.android.core.VaultHosts
import dev.detour.android.core.t
import dev.detour.android.terminal.Clipboard
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlin.math.roundToInt

/** What Undo brings back: a host, or a group with its hosts. */
private sealed interface Deleted {
    val label: String
    class HostItem(val vault: String, val host: Map<String, Any?>, override val label: String) : Deleted
    /** `moved`: into another group, not deleted. */
    class SharedGroup(val vault: String, val undo: Groups.Undo, override val label: String, val moved: Boolean = false) : Deleted
    class MineGroup(val vault: String, val layout: List<dev.detour.android.core.MyGroup>, override val label: String, val moved: Boolean = false) : Deleted
}

/** A group being named: a new one (`from` null) in the group `parent`, or one renamed. */
private data class Naming(val from: ListedGroup?, val parent: String = "")

/**
 * The hosts of one vault: the personal one or a team's (chips at the top switch, and new hosts go
 * to the one shown), in its groups or, in a team, this person's own. A tap connects; a hold opens
 * the menu, and a hold that moves drags the host to another place or group of the same vault.
 */
@Composable
fun HostsScreen() {
    var query by remember { mutableStateOf("") }
    /** The host editor: a host's id, or "" for a new one. */
    var editing by remember { mutableStateOf<String?>(null) }
    var deleted by remember { mutableStateOf<Deleted?>(null) }
    var ownLogin by remember { mutableStateOf<Host?>(null) }
    /** A team host whose versions are shown. */
    var historyOf by remember { mutableStateOf<Host?>(null) }
    var folderTeam by remember { mutableStateOf<PendingTeam?>(null) }
    var joining by remember { mutableStateOf(false) }
    var naming by remember { mutableStateOf<Naming?>(null) }
    /** A group whose settings (this person's login and proxy for its hosts) are open. */
    var groupSettings by remember { mutableStateOf<ListedGroup?>(null) }
    var addMenu by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val list = rememberLazyListState()
    val drag = remember { HostDrag() }
    var box by remember { mutableStateOf<LayoutCoordinates?>(null) }
    val density = LocalDensity.current

    // A join link opened the app: the form, filled in from it.
    LaunchedEffect(AppModel.pendingJoin) {
        if (AppModel.pendingJoin == null) return@LaunchedEffect
        if (AppModel.sync?.enabled == true) AppModel.pendingJoin = null else joining = true
    }

    val vaults = AppModel.vaults
    val vault: VaultHosts? = vaults.firstOrNull { it.id == AppModel.hostsVault } ?: vaults.firstOrNull()
    val mine = vault != null && vault.team && vault.id in AppModel.mineViews && vault.layout != null
    // Everyone arranges their own grouping; the shared one is for those who manage it.
    val canArrange = vault != null && (mine || vault.canManage)
    // The bar's button is drawn by the pinned title bar: it reads the current state, not the one it was made with.
    val arrangeNow by androidx.compose.runtime.rememberUpdatedState(canArrange)
    // Screenshots (debug builds): a host's editor or versions, once its vault is shown.
    if (dev.detour.android.Shots.screen != null) LaunchedEffect(vault?.id) {
        val v = vault ?: return@LaunchedEffect
        fun named(label: String) = v.hosts.firstOrNull { it.label == label }
        when (dev.detour.android.Shots.screen) {
            "host-new" -> if (!v.team) editing = ""
            "host-edit" -> named("web-1")?.let { editing = it.id }
            "host-cert" -> named("db-primary")?.let { editing = it.id }
            "host-route" -> named("web-2")?.let { editing = it.id }
            "group-settings" -> if (!v.team) Groups.list(v.hosts, v.groups, false).firstOrNull { it.name == "Production" }?.let { groupSettings = it }
            "team-record" -> if (v.team) named("api-1")?.let { historyOf = it }
        }
    }
    val q = query.trim().lowercase()
    val hosts = vault?.hosts?.let { all -> if (q.isEmpty()) all else all.filter { "${it.label} ${it.address} ${it.login} ${it.group}".lowercase().contains(q) } } ?: emptyList()
    val groups: List<ListedGroup> = when {
        vault == null -> emptyList()
        mine -> Groups.tree(Groups.listMine(hosts, vault.layout!!, vault.groups, q.isEmpty() && canArrange))
        else -> Groups.tree(Groups.list(hosts, vault.groups, q.isEmpty() && canArrange))
    }
    val groupNames = groups.map { it.name }.filter { it.isNotEmpty() }
    // While dragging, hosts can also go out of every group.
    val noneKey = if (mine) Groups.MINE_NONE else Groups.sharedKey("")
    val shown = if (drag.active && groups.none { it.key == noneKey }) groups + ListedGroup(noneKey, "", hosts = emptyList()) else groups
    val named = shown.any { it.name.isNotEmpty() }

    fun deleteHost(h: Host) = scope.launch {
        val removed = runCatching { VaultData.remove(h.vaultId, "hosts", h.id) }.onFailure { Hud.error(AppModel.describe(it)) }.getOrNull() ?: return@launch
        AppModel.reload()
        deleted = Deleted.HostItem(h.vaultId, removed, h.label)
    }

    fun deleteGroup(g: ListedGroup) {
        val v = vault ?: return
        scope.launch {
            if (mine) {
                val before = v.layout ?: return@launch
                if (runCatching { Groups.saveLayout(v.id, Groups.mineRemove(before, g.name)) }.onFailure { Hud.error(AppModel.describe(it)) }.isFailure) return@launch
                deleted = Deleted.MineGroup(v.id, before, g.label)
            } else {
                val undo = runCatching { Groups.removeGroup(v.id, g.name) }.onFailure { Hud.error(AppModel.describe(it)) }.getOrNull() ?: return@launch
                deleted = Deleted.SharedGroup(v.id, undo, g.label)
            }
            AppModel.reload()
        }
    }

    /** Puts a group, with those inside it, into another one ("": to the top). */
    fun moveGroup(g: ListedGroup, parent: String) {
        val v = vault ?: return
        scope.launch {
            runCatching {
                if (mine) {
                    val before = v.layout ?: return@launch
                    Groups.saveLayout(v.id, Groups.mineMove(before, g.name, parent))
                    deleted = Deleted.MineGroup(v.id, before, g.label, moved = true)
                } else deleted = Deleted.SharedGroup(v.id, Groups.moveGroup(v.id, g.name, parent), g.label, moved = true)
            }.onFailure { Hud.error(AppModel.describe(it)) }
            AppModel.reload()
        }
    }

    /** A group of mine that only a path names gets to be one first: its settings are kept by its id. */
    fun openSettings(g: ListedGroup) {
        val v = vault ?: return
        if (!mine || !g.implied) { groupSettings = g; return }
        scope.launch {
            val (layout, real) = Groups.mineReal(v.layout ?: return@launch, g.name)
            runCatching { Groups.saveLayout(v.id, layout) }.onFailure { Hud.error(AppModel.describe(it)) }.onSuccess { groupSettings = g.copy(key = Groups.mineKey(real.id), mine = real) }
            AppModel.reload()
        }
    }

    /** Puts the dragged host where it was dropped: shown at once, saved behind. */
    fun drop() {
        val v = vault ?: return
        scope.launch {
            if (!drag.settle()) return@launch
            // The gap closes and the row appears in it in the same frame.
            val (h, to) = drag.end() ?: return@launch
            runCatching {
                if (mine) {
                    val implied = shown.firstOrNull { it.key == to.group && it.implied }?.let { Groups.mineReal(v.layout!!, it.name) }
                    val layout = Groups.mineMoveHost(implied?.first ?: v.layout!!, groups, h.id, implied?.let { Groups.mineKey(it.second.id) } ?: to.group, to.before)
                    AppModel.showWhileSaving(v.copy(layout = layout)) { Groups.saveLayout(v.id, layout) }
                } else {
                    val group = shown.firstOrNull { it.key == to.group } ?: return@runCatching
                    val changes = Groups.moved(v.hosts, h.id, group.name, to.before)
                    AppModel.showWhileSaving(v.copy(hosts = Groups.applied(v.hosts, changes))) { Groups.moveHosts(v.id, changes) }
                }
            }.onFailure { Hud.error(AppModel.describe(it)) }
            AppModel.reload()
        }
    }

    LaunchedEffect(deleted) {
        if (deleted != null) { delay(6000); deleted = null }
    }

    // Near the top or the bottom while dragging, the list scrolls by itself.
    LaunchedEffect(drag.active) {
        if (!drag.active) return@LaunchedEffect
        val edge = with(density) { 72.dp.toPx() }
        while (drag.active) {
            withFrameNanos { }
            val b = box ?: continue
            val top = b.positionInRoot().y
            val bottom = top + b.size.height
            val y = drag.pointer.y
            val dy = when {
                y < top + edge -> -(top + edge - y) / 5f
                y > bottom - edge -> (y - (bottom - edge)) / 5f
                else -> 0f
            }
            if (dy != 0f) {
                list.scrollBy(dy.coerceIn(-28f, 28f))
                drag.retarget()
            }
        }
    }

    Box(
        Modifier.fillMaxSize().onGloballyPositioned { box = it }
            .followDrag(drag, { box }, { drag.moveTo(it, vault?.id ?: "") }, { drop() })
    ) {
        LazyColumn(Modifier.fillMaxSize(), state = list) {
            item {
                LargeTitle(t("Hosts")) {
                    Box {
                        BarIcon(Icons.Outlined.Add, t("New host")) { if (arrangeNow) addMenu = true else editing = "" }
                        DropdownMenu(addMenu, { addMenu = false }) {
                            DropdownMenuItem({ Text(t("New host")) }, { addMenu = false; editing = "" }, leadingIcon = { Icon(Icons.Outlined.Dns, null) })
                            DropdownMenuItem({ Text(t("New group")) }, { addMenu = false; naming = Naming(null) }, leadingIcon = { Icon(Icons.Outlined.CreateNewFolder, null) })
                        }
                    }
                }
                SearchField(query) { query = it }
                if (vaults.size > 1 && vault != null) VaultChips(vaults, vault, drag)
                // Switching vaults changes what is below at once, with it: animated, the groups of
                // one went before this had made room for the other's.
                if (vault?.team == true) {
                    Box(Modifier.padding(horizontal = 16.dp).padding(top = 8.dp)) {
                        Segmented(listOf(false to t("Shared groups"), true to t("My groups")), mine) { on -> AppModel.setMineView(vault, on) }
                    }
                }
            }
            if (q.isEmpty()) driveNeedsSection { folderTeam = it }
            if (vault == null || (vault.hosts.isEmpty() && shown.isEmpty())) {
                if (AppModel.driveSignIns.isEmpty() && AppModel.folderTeams.isEmpty()) {
                    item { EmptyState(Icons.Outlined.Dns, t("No hosts"), t("New host")) { editing = "" } }
                }
            } else if (shown.isEmpty()) {
                item { EmptyState(Icons.Outlined.Dns, t("No results")) }
            }
            for (g in shown) {
                groupSection(
                    g, drag,
                    title = g.label.ifEmpty { if (named) t("No group") else null },
                    settings = if (g.name.isNotEmpty()) ({ openSettings(g) }) else null,
                    rename = if (canArrange && g.name.isNotEmpty()) ({ naming = Naming(g, Groups.parent(g.name)) }) else null,
                    delete = { deleteGroup(g) },
                    addInside = { naming = Naming(null, g.name) },
                    // While searching not all groups are there to tell where it can go.
                    targets = if (q.isEmpty() && g.name.isNotEmpty()) (listOf("") + groupNames).filter { it != Groups.parent(g.name) && Groups.canMove(groupNames, g.name, it) } else emptyList(),
                    move = { moveGroup(g, it) },
                ) {
                    // An empty group: the gap of a host dragged over it takes the hint's place.
                    if (g.hosts.isEmpty() && (!g.inner || drag.active) && drag.target?.group != g.key) {
                        Box(Modifier.fillMaxWidth().heightIn(min = 44.dp).padding(16.dp, 10.dp), contentAlignment = Alignment.CenterStart) {
                            Text(t("Drag hosts here"), color = colors.secondary, fontSize = 15.sp)
                        }
                    }
                    g.hosts.forEachIndexed { i, h ->
                        DropGap(drag, g.key, h.id)
                        androidx.compose.runtime.key(h.id) {
                            HostRow(
                                h, g.key, drag, last = i == g.hosts.lastIndex,
                                canDrag = canArrange && (mine || h.editable) && q.isEmpty(),
                                edit = { editing = h.id }, delete = { deleteHost(h) }, ownLogin = { ownLogin = h }, history = { historyOf = h },
                            )
                        }
                    }
                    DropGap(drag, g.key, null)
                }
            }
            item { Spacer(Modifier.height(80.dp)) }
        }
        TitleBar()

        // The row being dragged, under the finger.
        val origin = box?.positionInRoot() ?: Offset.Zero
        drag.host?.let { h ->
            val lift by animateFloatAsState(if (drag.active) 1.03f else 1f, label = "lift")
            Box(
                Modifier.offset { IntOffset((drag.left - origin.x).roundToInt(), (drag.pointer.y - drag.grab.y - origin.y).roundToInt()) }
                    .width(with(density) { drag.size.width.toDp() }).height(with(density) { drag.size.height.toDp() })
                    .graphicsLayer { scaleX = lift; scaleY = lift }
                    .shadow(10.dp, RoundedCornerShape(10.dp)).clip(RoundedCornerShape(10.dp)).background(colors.cell)
                    .alpha(if (drag.overVault != null) 0.6f else 1f)
            ) {
                Row(Modifier.fillMaxSize().padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) { HostText(h) }
            }
        }

        // A host dragged onto another vault: it doesn't go there, said where the finger doesn't cover it.
        AnimatedVisibility(drag.overVault != null, Modifier.align(Alignment.BottomCenter), enter = slideInVertically { it } + fadeIn(), exit = slideOutVertically { it } + fadeOut()) {
            Row(
                Modifier.padding(16.dp).shadow(6.dp, RoundedCornerShape(14.dp)).clip(RoundedCornerShape(14.dp)).background(colors.cell).padding(horizontal = 16.dp, vertical = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.Outlined.Lock, null, tint = colors.secondary, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(10.dp))
                Text(t("Can't move hosts between vaults"), color = colors.label, fontSize = 15.sp)
            }
        }
        UndoBar(deleted?.let { t(if (it is Deleted.SharedGroup && it.moved || it is Deleted.MineGroup && it.moved) "Moved %@" else "Deleted %@", it.label) }, Modifier.align(Alignment.BottomCenter)) {
            val d = deleted ?: return@UndoBar
            deleted = null
            scope.launch {
                runCatching {
                    when (d) {
                        is Deleted.HostItem -> VaultData.save(d.vault, "hosts", d.host)
                        is Deleted.SharedGroup -> Groups.undo(d.vault, d.undo)
                        is Deleted.MineGroup -> Groups.saveLayout(d.vault, d.layout)
                    }
                }.onFailure { Hud.error(AppModel.describe(it)) }
                AppModel.reload()
            }
        }
    }
    editing?.let { id -> HostEditor(id.ifEmpty { null }, vault?.id ?: VaultData.PERSONAL) { editing = null } }
    ownLogin?.let { h -> OwnLoginEditor(h) { ownLogin = null } }
    historyOf?.let { h -> RecordHistorySheet(h.vaultId, h.id, h.label) { historyOf = null } }
    folderTeam?.let { t -> TeamFromDriveSheet(t) { folderTeam = null } }
    if (joining) SyncJoinSheet { joining = false }
    groupSettings?.let { g -> vault?.let { v -> GroupSettingsSheet(v, g) { groupSettings = null } } }
    naming?.let { n ->
        GroupNameDialog(n.from?.label ?: "", close = { naming = null }) { typed ->
            val v = vault ?: return@GroupNameDialog
            val from = n.from
            val name = Groups.joined(n.parent, Groups.clean(typed))
            naming = null
            // Renamed, it takes the groups inside it along: they must not end up among those of another.
            if (if (from != null) Groups.exists(groupNames.filter { !Groups.within(it, from.name) }, name) else groupNames.any { it.equals(name, ignoreCase = true) }) {
                Hud.error(t("There is already a group with this name"))
                return@GroupNameDialog
            }
            scope.launch {
                runCatching {
                    when {
                        mine && from != null -> Groups.saveLayout(v.id, Groups.mineRename(v.layout!!, from.name, name))
                        mine -> Groups.saveLayout(v.id, Groups.mineAdd(v.layout!!, name))
                        from != null -> Groups.renameGroup(v.id, from.name, name)
                        else -> Groups.addGroup(v.id, name)
                    }
                }.onFailure { Hud.error(AppModel.describe(it)) }
                AppModel.reload()
            }
        }
    }
}

/** The vaults to show hosts from: the personal one and the teams. While a host is dragged, the others dim and lock. */
@Composable
private fun VaultChips(vaults: List<VaultHosts>, current: VaultHosts, drag: HostDrag) {
    Column {
        Row(
            Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp).padding(top = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            for (v in vaults) {
                val selected = v.id == current.id
                val bg by animateColorAsState(if (selected) colors.accent else colors.fill, label = "chip")
                val dim by animateFloatAsState(if (drag.active && !selected) 0.35f else 1f, label = "dim")
                Row(
                    Modifier.onGloballyPositioned { drag.vault(v.id, it.boundsInRoot()) }
                        .alpha(dim).clip(RoundedCornerShape(50)).background(bg)
                        .clickable(remember { MutableInteractionSource() }, null, enabled = !drag.active) { AppModel.showVault(v.id) }
                        .padding(horizontal = 14.dp, vertical = 7.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (drag.active && !selected) {
                        Icon(Icons.Outlined.Lock, null, tint = colors.label, modifier = Modifier.size(14.dp))
                        Spacer(Modifier.width(5.dp))
                    }
                    Text(v.name ?: t("Personal"), color = if (selected) Color.White else colors.label, fontSize = 15.sp, fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium, maxLines = 1)
                }
            }
        }
    }
}

/** A group of hosts: its header (its menu behind "…" or a hold, for a named group) and its rows. */
private fun LazyListScope.groupSection(g: ListedGroup, drag: HostDrag, title: String?, settings: (() -> Unit)?, rename: (() -> Unit)?, delete: () -> Unit, addInside: () -> Unit, targets: List<String>, move: (String) -> Unit, rows: @Composable () -> Unit) {
    item(key = g.key) {
        var top by remember { mutableStateOf(0f) }
        var open by remember { mutableStateOf(false) }
        var moving by remember { mutableStateOf(false) }
        DisposableEffect(g.key) { onDispose { drag.sectionGone(g.key) } }
        // Groups come and go at once (another vault, a host moved out of its last place: fading, it
        // would show that host again); the rest move to their places.
        Column(Modifier.animateItem(fadeInSpec = null, fadeOutSpec = null).padding(horizontal = 16.dp).padding(start = (16 * g.depth.coerceAtMost(4)).dp, top = if (g.depth > 0) 10.dp else if (title != null) 18.dp else 22.dp).onGloballyPositioned { top = it.positionInRoot().y }) {
            if (title != null) {
                val named = settings != null
                Box {
                    val interaction = remember { MutableInteractionSource() }
                    Row(
                        Modifier.fillMaxWidth()
                            .then(if (named) Modifier.tapHoldDrag(interaction, onClick = {}, onHold = { open = true }, drag = null) else Modifier),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            title.uppercase(), color = colors.secondary, fontSize = 13.sp, maxLines = 1,
                            overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f).padding(start = 16.dp, bottom = 6.dp, top = 4.dp),
                        )
                        // The group's menu: its settings, and renaming and deleting it. It opens at this button.
                        if (named) Box {
                            Box(
                                Modifier.size(36.dp, 28.dp).clip(RoundedCornerShape(8.dp)).clickable { open = true },
                                contentAlignment = Alignment.Center,
                            ) {
                                Icon(androidx.compose.material.icons.Icons.Outlined.MoreHoriz, t("Settings"), tint = colors.secondary, modifier = Modifier.size(20.dp))
                            }
                            DropdownMenu(open, { open = false }) {
                                DropdownMenuItem({ Text(t("Settings")) }, { open = false; settings?.invoke() }, leadingIcon = menuIcon("Settings"))
                                if (rename != null) {
                                    DropdownMenuItem({ Text(t("New group inside")) }, { open = false; addInside() }, leadingIcon = { Icon(Icons.Outlined.CreateNewFolder, null) })
                                    DropdownMenuItem({ Text(t("Rename")) }, { open = false; rename() }, leadingIcon = menuIcon("Rename"))
                                    if (targets.isNotEmpty()) DropdownMenuItem({ Text(t("Move to group")) }, { open = false; moving = true }, leadingIcon = { Icon(Icons.Outlined.Folder, null) })
                                    DropdownMenuItem({ Text(t("Delete"), color = colors.red) }, { open = false; delete() }, leadingIcon = menuIcon("Delete"))
                                }
                            }
                            // Where the group can go, as the tree it goes into.
                            DropdownMenu(moving, { moving = false }) {
                                for (to in targets) DropdownMenuItem(
                                    { Text(if (to.isEmpty()) t("Top level") else Groups.leaf(to), Modifier.padding(start = (16 * (Groups.up(to).size - 1).coerceAtLeast(0)).dp)) },
                                    { moving = false; move(to) },
                                )
                            }
                        }
                    }
                }
            }
            Column(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(colors.cell)
                    .onGloballyPositioned { drag.section(g.key, it.boundsInRoot(), g.hosts.map { h -> h.id }, top) }
            ) { rows() }
        }
    }
}

/** Where the dragged host would land opens up: before the row `before` (or at the end, null) of a group. */
@Composable
private fun DropGap(drag: HostDrag, group: String, before: String?) {
    // Gone at once when the drag ends: the row it was kept for is in its place then.
    if (!drag.active) return
    val density = LocalDensity.current
    val to = drag.target
    val open = to != null && to.group == group && to.before == before
    val height by androidx.compose.animation.core.animateDpAsState(
        if (open) with(density) { drag.size.height.toDp() } else 0.dp,
        androidx.compose.animation.core.spring(stiffness = androidx.compose.animation.core.Spring.StiffnessMediumLow), label = "gap",
    )
    if (height > 0.dp) Spacer(Modifier.fillMaxWidth().height(height).then(if (open) Modifier.onGloballyPositioned { drag.gapTop = it.positionInRoot().y } else Modifier))
}

@Composable
private fun RowScope.HostText(host: Host) {
    CellText(host.label, "${host.login}@${host.address}${if (host.port == 22) "" else ":${host.port}"}", mono = true)
}

@Composable
private fun HostRow(host: Host, group: String, drag: HostDrag, last: Boolean, canDrag: Boolean, edit: () -> Unit, delete: () -> Unit, ownLogin: () -> Unit, history: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    val interaction = remember { MutableInteractionSource() }
    val highlight = rememberTapHighlight(interaction)
    val dragged = drag.host?.id == host.id
    DisposableEffect(host.id) { onDispose { drag.rowGone(host.id) } }
    var rowHeight by remember { mutableStateOf(0) }
    Box(Modifier.onGloballyPositioned { drag.row(host.id, it.boundsInRoot()); if (!dragged) rowHeight = it.size.height }) {
        // Lifted: out of the list, a gap of its height opens where it would land (here, at first).
        if (!dragged) SwipeActions(if (host.editable) listOf(deleteAction(delete), editAction(edit)) else emptyList()) {
            Column(Modifier.background(colors.fill.copy(alpha = colors.fill.alpha * highlight.value))) {
                Row(
                    Modifier.fillMaxWidth().heightIn(min = 44.dp)
                        .tapHoldDrag(
                            interaction,
                            onClick = { AppModel.open(host) },
                            onHold = { menu = true },
                            drag = if (canDrag) ({ at -> menu = false; drag.start(host, group, at) }) else null,
                        )
                        .padding(horizontal = 16.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) { HostText(host) }
                if (!last) HorizontalDivider(Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = colors.separator)
            }
        }
        // The menu's anchor keeps the row's size while the row is lifted out of the list, so the
        // menu, closing as the drag begins, fades where it opened.
        Box(
            Modifier.fillMaxWidth().layout { m, c ->
                val p = m.measure(androidx.compose.ui.unit.Constraints.fixed(c.maxWidth, rowHeight))
                layout(p.width, 0) { p.place(0, 0) }
            }
        ) {
            DropdownMenu(menu, { menu = false }) {
                DropdownMenuItem(leadingIcon = menuIcon("Connect"), text = { Text(t("Connect")) }, onClick = { menu = false; AppModel.open(host) })
                DropdownMenuItem(leadingIcon = menuIcon("Files"), text = { Text(t("Files")) }, onClick = { menu = false; AppModel.openFiles(host) })
                DropdownMenuItem(leadingIcon = menuIcon("Copy ssh command"), text = { Text(t("Copy ssh command")) }, onClick = {
                    menu = false
                    Clipboard.copy("ssh " + (if (host.port == 22) "" else "-p ${host.port} ") + "${host.login}@${host.address}")
                })
                if (host.vaultId != VaultData.PERSONAL) {
                    DropdownMenuItem(leadingIcon = menuIcon("My login"), text = { Text(t("My login")) }, onClick = { menu = false; ownLogin() })
                    DropdownMenuItem(leadingIcon = menuIcon("History"), text = { Text(t("History")) }, onClick = { menu = false; history() })
                }
                if (host.editable) {
                    DropdownMenuItem(leadingIcon = menuIcon("Edit"), text = { Text(t("Edit")) }, onClick = { menu = false; edit() })
                    DropdownMenuItem(leadingIcon = menuIcon("Delete"), text = { Text(t("Delete"), color = colors.red) }, onClick = { menu = false; delete() })
                }
            }
        }
    }
}

/** Names a new group or renames one. */
@Composable
private fun GroupNameDialog(initial: String, close: () -> Unit, done: (String) -> Unit) {
    var name by remember { mutableStateOf(initial) }
    fun finish() {
        val n = name.trim()
        if (n.isEmpty() || n == initial) close() else done(n)
    }
    AlertDialog(
        onDismissRequest = close,
        title = { Text(if (initial.isEmpty()) t("New group") else t("Rename")) },
        text = { Field(name, { name = it }, t("Name"), onDone = { finish() }) },
        confirmButton = { TextButton({ finish() }) { Text(if (initial.isEmpty()) t("Create") else t("Save")) } },
        dismissButton = { TextButton(close) { Text(t("Cancel")) } },
        containerColor = colors.background,
        titleContentColor = colors.label,
    )
}

/** iOS's search field under a large title. */
@Composable
fun SearchField(query: String, onChange: (String) -> Unit) {
    Box(Modifier.padding(horizontal = 16.dp).padding(bottom = 4.dp)) {
        Field(query, onChange, t("Search"), search = true, ime = ImeAction.Search)
    }
}

/** "Deleted X" with Undo, over the bottom of a screen for a few seconds. */
@Composable
fun UndoBar(text: String?, modifier: Modifier = Modifier, undo: () -> Unit) {
    AnimatedVisibility(text != null, modifier, enter = slideInVertically { it } + fadeIn(), exit = slideOutVertically { it } + fadeOut()) {
        Row(
            Modifier.padding(16.dp).fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(colors.cell).padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(text ?: "", color = colors.label, fontSize = 15.sp, maxLines = 1, modifier = Modifier.weight(1f))
            BarButton(t("Undo"), bold = true, onClick = undo)
        }
    }
}
