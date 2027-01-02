package dev.detour.android.ui

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.detour.android.AppModel
import dev.detour.android.core.Core
import dev.detour.android.core.CoreFailure
import dev.detour.android.core.HostCertificate
import dev.detour.android.core.PersonalVault
import dev.detour.android.core.Tags
import dev.detour.android.core.VaultData
import dev.detour.android.core.SshKey
import dev.detour.android.core.bool
import dev.detour.android.core.int
import dev.detour.android.core.list
import dev.detour.android.core.obj
import dev.detour.android.core.str
import dev.detour.android.core.t
import kotlinx.coroutines.launch

/**
 * Adds a host to a vault (the personal one or a team's), or changes one. Fields the phone doesn't show
 * (agent forwarding...) are kept as they are.
 */
@Composable
fun HostEditor(hostId: String?, vault: String = VaultData.PERSONAL, close: () -> Unit) {
    var original by remember { mutableStateOf<Map<String, Any?>?>(null) }
    var label by remember { mutableStateOf("") }
    var address by remember { mutableStateOf("") }
    var port by remember { mutableStateOf("22") }
    var user by remember { mutableStateOf("") }
    var group by remember { mutableStateOf("") }
    var tags by remember { mutableStateOf("") }
    /** The tags the vault's hosts and snippets have. */
    var knownTags by remember { mutableStateOf<List<String>>(emptyList()) }
    var auth by remember { mutableStateOf("password") }
    var keyId by remember { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var hasPassword by remember { mutableStateOf(false) }
    var keys by remember { mutableStateOf<List<SshKey>>(emptyList()) }
    /** The certificate the host logs in with, as saved. */
    var certificate by remember { mutableStateOf<HostCertificate?>(null) }
    /** The way to the host: "" direct, "p:<id>" a saved proxy, "j:<host id>" through a host, "legacy" as an older version wrote it. */
    var route by remember { mutableStateOf("") }
    var routeBefore by remember { mutableStateOf("") }
    var routes by remember { mutableStateOf<List<Pair<String, String>>>(emptyList()) }
    var oldAlgorithms by remember { mutableStateOf(false) }
    var loaded by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    val focus = remember { FocusRequester() }
    val list = androidx.compose.foundation.lazy.rememberLazyListState()

    val portNumber = port.trim().toIntOrNull()?.takeIf { it in 1..65535 }
    val ready = loaded && address.isNotBlank() && user.isNotBlank() && portNumber != null && (auth != "key" || keyId.isNotEmpty())

    LaunchedEffect(Unit) {
        val v = runCatching { VaultData.get(vault) }.getOrDefault(emptyMap())
        keys = v["keys"].list().map { SshKey.from(it.obj()) }
        // The way to it: a saved proxy of the same vault, or another of its hosts.
        val all = v["hosts"].list().map { it.obj() }
        val wasProxy = hostId?.let { id -> all.firstOrNull { it.str("id") == id } }?.get("proxy")?.obj()
        val wasProxyId = hostId?.let { id -> all.firstOrNull { it.str("id") == id } }?.str("proxyId")
        route = when {
            wasProxyId != null -> "p:$wasProxyId"
            wasProxy?.str("type") == "jump" -> "j:${wasProxy.str("hostId")}"
            wasProxy != null && wasProxy.isNotEmpty() -> "legacy"
            else -> ""
        }
        routeBefore = route
        routes = buildList {
            add("" to t("Not set"))
            if (route == "legacy" && wasProxy != null) add("legacy" to "${wasProxy.str("type")?.uppercase()} ${wasProxy.str("address") ?: ""}:${(wasProxy["port"] as? Number)?.toInt() ?: ""}")
            v["proxies"].list().map { it.obj() }.forEach { p -> add("p:${p.str("id")}" to (p.str("name") ?: "")) }
            all.filter { it.str("id") != hostId }.forEach { h -> add("j:${h.str("id")}" to t("Through %@", h.str("label") ?: h.str("address") ?: "")) }
        }
        knownTags = Tags.known(v["hosts"].list() + v["snippets"].list())
        val h = hostId?.let { id -> v["hosts"].list().map { it.obj() }.firstOrNull { it.str("id") == id } }
        if (h != null) {
            original = h
            label = h.str("label") ?: ""
            address = h.str("address") ?: ""
            port = (h.int("port") ?: 22).toString()
            user = h.str("user") ?: ""
            group = h.str("group") ?: ""
            tags = Tags.of(h).joinToString(", ")
            hasPassword = h.bool("hasPassword") ?: false
            oldAlgorithms = h.bool("oldAlgorithms") ?: false
            val a = h["auth"].obj()
            auth = a.str("type") ?: "password"
            keyId = a.str("keyId") ?: ""
            certificate = runCatching { HostCertificate.from(Core.call("host_certificate", mapOf("vaultId" to vault, "hostId" to hostId))) }.getOrNull()
        } else {
            runCatching { focus.requestFocus() }
        }
        if (keyId.isEmpty()) keyId = keys.firstOrNull()?.id ?: ""
        loaded = true
    }

    fun save() {
        if (!ready || busy) return
        busy = true
        error = null
        val a = address.trim()
        val h = (original ?: mapOf("id" to PersonalVault.newId())).toMutableMap()
        h["address"] = a
        h["label"] = label.trim().ifEmpty { a }
        h["port"] = portNumber
        h["user"] = user.trim()
        h["group"] = dev.detour.android.core.Groups.clean(group)
        h["tags"] = Tags.parse(tags)
        h["oldAlgorithms"] = oldAlgorithms
        // Unchanged, the host keeps what older versions on other devices know how to reach it by.
        if (route != routeBefore) when {
            route.startsWith("p:") -> { h["proxyId"] = route.removePrefix("p:"); h.remove("proxy") }
            route.startsWith("j:") -> { h["proxy"] = mapOf("type" to "jump", "hostId" to route.removePrefix("j:")); h.remove("proxyId") }
            route == "" -> { h.remove("proxy"); h.remove("proxyId") }
        }
        when (auth) {
            "key" -> h["auth"] = mapOf("type" to "key", "keyId" to keyId)
            "agent" -> h["auth"] = mapOf("type" to "agent")
            else -> {
                h["auth"] = mapOf("type" to "password")
                if (password.isNotEmpty()) h["newPassword"] = password
            }
        }
        scope.launch {
            try {
                VaultData.save(vault, "hosts", h)
                AppModel.reload()
                close()
            } catch (f: CoreFailure) {
                error = f["message"] ?: f.kind
            } catch (e: Exception) {
                error = e.message
            }
            busy = false
        }
    }

    Sheet(close) {
        SheetBar(
            if (hostId == null) t("New host") else t("Edit host"),
            left = { BarButton(t("Cancel"), onClick = close) },
            right = { if (busy) CircularProgressIndicator(color = colors.accent) else BarButton(t("Save"), bold = true, enabled = ready) { save() } },
        )
        // Screenshots (debug builds): the certificate's rows, below the keys.
        if (dev.detour.android.Shots.at("host-edit", "host-cert")) LaunchedEffect(loaded) {
            if (!loaded) return@LaunchedEffect
            // Once the sheet is up: scrolled while it rises, the list starts over at the top.
            kotlinx.coroutines.delay(1500)
            list.animateScrollToItem(list.layoutInfo.totalItemsCount.coerceAtLeast(1) - 1)
        }
        LazyColumn(Modifier.fillMaxSize().imePadding(), state = list) {
            section {
                FieldCell(address, { address = it }, t("Address"), plain = true, modifier = Modifier.focusRequester(focus))
                FieldCell(user, { user = it }, t("User"), plain = true)
                FieldCell(port, { port = it }, t("Port"), number = true)
                FieldCell(label, { label = it }, address.trim().ifEmpty { t("Name") }, last = true)
            }
            section {
                Box(Modifier.padding(12.dp)) {
                    Segmented(
                        buildList {
                            add("password" to t("Password"))
                            if (keys.isNotEmpty()) add("key" to t("Key"))
                            if (auth == "agent") add("agent" to "ssh-agent")
                        },
                        auth,
                    ) { auth = it }
                }
                if (auth == "password") {
                    FieldCell(password, { password = it }, if (hasPassword) t("Saved; type to change") else t("Ask when connecting"), secure = true, last = true)
                } else if (auth == "key") {
                    keys.forEachIndexed { i, k ->
                        Cell(last = i == keys.lastIndex, onClick = { keyId = k.id }) {
                            CellText(k.name, k.kind)
                            if (k.id == keyId) Text("✓", color = colors.accent, fontSize = 17.sp)
                        }
                    }
                }
            }
            val cert = certificate
            if (cert != null && auth == "key" && keyId == original?.get("auth")?.obj()?.str("keyId")) {
                section {
                    Cell(last = cert.forUser && !cert.certificate.warns) {
                        Text(t("Certificate"), color = colors.label, fontSize = 17.sp)
                        Spacer(Modifier.width(16.dp))
                        Text(cert.certificate.validity, color = if (cert.certificate.warns) colors.orange else colors.secondary, fontSize = 17.sp, textAlign = TextAlign.End, modifier = Modifier.weight(1f))
                    }
                    if (cert.certificate.warns) Cell(last = cert.forUser) { Text(cert.certificate.stateText, color = colors.orange, fontSize = 15.sp) }
                    if (!cert.forUser) Cell(last = true) { Text(t("Not valid for user %@", cert.user), color = colors.orange, fontSize = 15.sp) }
                }
            }
            section {
                FieldCell(group, { group = it }, t("Group"), last = true, ime = androidx.compose.ui.text.input.ImeAction.Done, onDone = { save() })
            }
            section(key = "tags") { TagsCell(tags, { tags = it }, t("Tags"), knownTags) }
            section(key = "route") {
                PickCell(t("Proxy"), route, routes, last = true, openAtFirst = dev.detour.android.Shots.at("host-route")) { route = it }
            }
            section(key = "old") {
                ToggleCell(t("Old encryption"), oldAlgorithms, last = !oldAlgorithms) { oldAlgorithms = it }
                if (oldAlgorithms) Cell(last = true) { Text(t("Weak: only for a device that has nothing better"), color = colors.orange, fontSize = 15.sp) }
            }
            error?.let { e -> item { Text(e, color = colors.red, fontSize = 13.sp, modifier = Modifier.padding(32.dp, 8.dp)) } }
        }
    }
}
