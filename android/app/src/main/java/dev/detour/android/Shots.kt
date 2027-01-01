package dev.detour.android

import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.util.Base64
import dev.detour.android.core.Core
import dev.detour.android.core.Host
import dev.detour.android.core.PersonalVault
import dev.detour.android.core.VaultData
import dev.detour.android.core.bool
import dev.detour.android.core.list
import dev.detour.android.core.obj
import dev.detour.android.core.str
import dev.detour.android.files.FilesSession
import dev.detour.android.terminal.TerminalSession
import dev.detour.android.terminal.hideKeyboard
import dev.detour.android.terminal.showKeyboard
import kotlinx.coroutines.delay
import java.io.File

/**
 * Screenshots of every screen (debug builds only): launched with the extra `shot=<screen>`, the
 * app fills a vault of its own (a folder apart from the real one) with sample hosts, keys with
 * certificates, a team with history, and opens that screen. `scripts/screenshots.sh` runs it on
 * an emulator, with a real SSH server for the terminal and the files and the keys' certificates
 * made that day (`certs`, see scripts/shot-certs.sh).
 */
object Shots {
    /** The screen asked for; null when the app runs as usual. */
    var screen: String? = null
        private set
    private var certs: String? = null
    /** The SSH server the terminal and the files open, and the key it lets in. */
    private var sshKey: String? = null
    private var sshPort = 22

    /** The host the terminal and the files open. */
    const val LOCAL = "build-server"
    const val TEAM = "Platform"
    private const val PASSWORD = "screenshots only"

    fun at(vararg names: String) = screen in names

    /** Reads the launch's extras: before anything calls the core, which then keeps its vault apart. */
    fun begin(context: Context, intent: Intent?) {
        if (context.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE == 0) return
        val s = intent?.getStringExtra("shot") ?: return
        screen = s
        fun text(extra: String) = intent.getStringExtra(extra)?.let { String(Base64.decode(it, Base64.DEFAULT)) }
        certs = text("certs")
        sshKey = text("key")
        sshPort = intent.getStringExtra("sshPort")?.toIntOrNull() ?: 22
        // Making a vault: none there yet, each time.
        val dir = File(context.filesDir, if (s == "setup") "shots-setup" else "shots")
        if (s == "setup") dir.deleteRecursively()
        dir.mkdirs()
        Core.useFolder(dir.path)
        folder = dir
    }

    private var folder: File? = null

    /** The sample vault, made on the first launch and unlocked on the next ones (left locked for the lock screen). */
    suspend fun prepare() {
        val s = screen ?: return
        if (s == "setup") return
        val st = runCatching { Core.call("vault_status").obj() }.getOrDefault(emptyMap())
        if (st.bool("initialized") != true) {
            runCatching { Core.call("vault_create", mapOf("masterPassword" to PASSWORD)) }
        } else if (st.bool("unlocked") != true) {
            runCatching { Core.call("vault_unlock", mapOf("masterPassword" to PASSWORD)) }
        }
        // Filled once; a fill cut short (the app stopped meanwhile) goes on where it was.
        val filled = File(folder ?: return, "filled")
        if (!filled.exists()) runCatching { seed() }.onSuccess { filled.writeText("") }.onFailure { android.util.Log.e("DetourShots", "fill", it) }
        if (s == "lock") runCatching { Core.call("vault_lock") }
    }

    private fun newId() = PersonalVault.newId()

    private fun host(label: String, group: String, address: String, user: String, keyId: String? = null, port: Int = 22, jump: String? = null): Map<String, Any?> =
        mapOf(
            "id" to newId(), "label" to label, "group" to group, "address" to address, "port" to port, "user" to user, "tags" to emptyList<String>(),
            "auth" to (keyId?.let { mapOf("type" to "key", "keyId" to it) } ?: mapOf("type" to "password")),
            "proxy" to jump?.let { mapOf("type" to "jump", "hostId" to it) },
        ).filterValues { it != null }

    private suspend fun seed() {
        val personal = VaultData.PERSONAL
        val had = PersonalVault.get()["keys"].list().mapNotNull { it.obj().str("name") }.toSet()
        if (LOCAL !in had) sshKey?.let { Core.call("key_import", mapOf("vaultId" to personal, "name" to LOCAL, "text" to it, "remember" to true)) }
        if ("deploy" !in had) Core.call("key_generate", mapOf("vaultId" to personal, "name" to "deploy", "algorithm" to "ed25519", "remember" to true))
        // Blocks of a name, a certificate line and the private key, apart by `---`.
        certs?.split(Regex("\r?\n---\r?\n"))?.forEach { block ->
            val lines = block.trim().lines()
            if (lines.size < 3 || lines[0].trim() in had) return@forEach
            runCatching {
                Core.call(
                    "key_import",
                    mapOf("vaultId" to personal, "name" to lines[0].trim(), "text" to lines.drop(2).joinToString("\n") + "\n", "remember" to true, "certificate" to lines[1].trim()),
                )
            }.onFailure { android.util.Log.e("DetourShots", "certificate ${lines[0]}", it) }
        }
        val keys = PersonalVault.get()["keys"].list().map { it.obj() }.associate { (it.str("name") ?: "") to (it.str("id") ?: "") }
        val bastion = host("bastion", "Production", "203.0.113.10", "ops")
        val hosts = listOf(
            host("web-1", "Production", "10.0.1.11", "deploy", keys["ci-deploy"]) + ("tags" to listOf("nginx", "prod")),
            host("web-2", "Production", "10.0.1.12", "deploy", jump = bastion["id"] as String),
            host("db-primary", "Production", "10.0.2.5", "postgres", keys["ci-deploy"]) + ("tags" to listOf("postgres", "prod")),
            bastion,
            host("staging", "Staging", "staging.acme.io", "deploy"),
            host("ci-runner", "Staging", "10.0.9.3", "runner", keys["deploy"]),
            host(LOCAL, "Lab", "10.0.2.2", "deploy", keys[LOCAL], port = sshPort),
        )
        fun hostId(label: String) = hosts.first { it["label"] == label }["id"]
        PersonalVault.edit { v ->
            v["hosts"] = hosts
            v["groups"] = listOf("Production", "Staging", "Lab").mapIndexed { i, name -> mapOf("id" to newId(), "name" to name, "order" to (i + 1).toDouble()) }
            v["snippets"] = listOf(
                "Disk usage" to "df -h",
                "Top processes" to "ps aux | sort -rk 3 | head",
                "Follow nginx logs" to "journalctl -fu nginx",
                "Restart nginx" to "sudo systemctl restart nginx",
            ).map { (name, command) -> mapOf("id" to newId(), "name" to name, "command" to command, "tags" to if ("nginx" in command) listOf("nginx") else null) }
            v["proxies"] = listOf(
                mapOf("id" to newId(), "name" to "Office SOCKS", "kind" to mapOf("type" to "socks5", "address" to "10.20.0.1", "port" to 1080, "user" to "")),
                mapOf("id" to newId(), "name" to "Corporate HTTP", "kind" to mapOf("type" to "http", "address" to "proxy.acme.lan", "port" to 3128, "user" to "")),
            )
            v["tunnels"] = listOf(
                mapOf("id" to newId(), "name" to "Postgres", "kind" to "local", "bindPort" to 5432, "viaHostId" to hostId("db-primary"), "target" to "127.0.0.1:5432"),
                mapOf("id" to newId(), "name" to "Grafana", "kind" to "local", "bindPort" to 3000, "viaHostId" to hostId("web-1"), "target" to "10.0.3.7:3000"),
            )
        }
        seedTeam()
    }

    /** A team kept in a folder here, with members and a few changes to look back on. */
    private suspend fun seedTeam() {
        if (Core.call("teams_list").list().any { it.obj()["view"].obj().str("name") == TEAM }) return
        val dir = File(folder ?: return, "teams/platform").apply { parentFile?.mkdirs() }
        val recovery = Core.call("recovery_key_new") as? String ?: return
        Core.call("team_create", mapOf("path" to dir.path, "name" to TEAM, "myName" to "Alex Morgan", "recoveryKey" to recovery))
        val id = Core.call("teams_list").list().map { it.obj() }.firstOrNull { it["view"].obj().str("name") == TEAM }?.str("id") ?: return
        listOf(
            Triple("Maria Ivanova", "admin", "detour17n7qfddalov3kmh7yqk5v6xy46tuipi7oxdyod45rld274xfjnjca6jwjnvl2csuhcbf5fchqpdatxsvxqe5mzkduaavuicc2cqqmvz4jlcsc"),
            Triple("Daniel Kim", "member", "detour1gvxiarz37ep642nifflywbu6mquf6cbgahqjji2wezpwee4q5jjeiiyepzggpoqcgksc3m4rkwuawpoq2ibing3akqejyezgwbpbjio6lsruk"),
            Triple("Priya Shah", "member", "detour1gdl447izk2tdvybcpuujxzzptdryfyg7t2d76xh455hgrkrh4qextnn7repc2vnhif6eu3r2rfxms737bei5dqb5fem7hmdchwtpc45i2xyku"),
        ).forEach { (name, role, detourId) ->
            runCatching { Core.call("team_member_add", mapOf("id" to id, "detourId" to detourId, "name" to name, "role" to role, "access" to if (role == "admin") "edit" else "secret")) }
        }
        val api1 = host("api-1", "API", "10.1.0.11", "deploy")
        val redis = host("redis", "Data", "10.1.0.30", "deploy")
        val jenkins = host("old-jenkins", "CI", "10.1.0.90", "jenkins")
        suspend fun change(edit: (MutableMap<String, Any?>) -> Unit) = runCatching { VaultData.edit(id, edit) }.onFailure { android.util.Log.e("DetourShots", "team", it) }
        fun MutableMap<String, Any?>.hosts(edit: (MutableList<Map<String, Any?>>) -> Unit) {
            val list = this["hosts"].list().map { it.obj() }.toMutableList()
            edit(list)
            this["hosts"] = list
        }
        fun MutableList<Map<String, Any?>>.update(hostId: Any?, field: String, value: Any?) {
            val i = indexOfFirst { it["id"] == hostId }
            if (i >= 0) this[i] = this[i] + (field to value)
        }
        change { v -> v.hosts { it += listOf(api1, host("api-2", "API", "10.1.0.12", "deploy"), redis, jenkins) } }
        change { v -> v["snippets"] = v["snippets"].list() + mapOf("id" to newId(), "name" to "Deploy API", "command" to "./deploy.sh api --rolling") }
        change { v -> v.hosts { it.update(api1["id"], "address", "10.1.0.21") } }
        change { v -> v.hosts { it.update(redis["id"], "label", "redis-cache") } }
        change { v -> v.hosts { list -> list.removeAll { it["id"] == jenkins["id"] } } }
        change { v -> v.hosts { it += host("grafana", "Monitoring", "10.1.0.40", "deploy") } }
        change { v -> v.hosts { it.update(api1["id"], "user", "api") } }
    }

    /** The team made for the screenshots. */
    fun teamId(): String? = AppModel.vaults.firstOrNull { it.team && it.name == TEAM }?.id

    /** A host of the personal vault, or of the team, by its name. */
    fun host(label: String, team: Boolean = false): Host? =
        AppModel.vaults.firstOrNull { if (team) it.team else !it.team }?.hosts?.firstOrNull { it.label == label }

    /** Opens what the screen needs, once the vault is shown. */
    suspend fun drive() {
        val s = screen ?: return
        var local: Host? = null
        for (i in 0 until 60) {
            local = host(LOCAL)
            if (local != null) break
            delay(250)
        }
        // Every screen starts on the personal vault's hosts, but the team's own.
        AppModel.showVault(if (s == "team-hosts" || s == "team-record") teamId() ?: VaultData.PERSONAL else VaultData.PERSONAL)
        when (s) {
            "terminal", "keyskb", "editor" -> {
                val t = terminal(local ?: return) ?: return
                delay(800)
                t.run("clear")
                delay(300)
                t.run("ls")
                delay(300)
                t.run("tail -n 7 logs/app.log")
                delay(1200)
                val view = t.view
                if (s == "terminal") {
                    view?.let { showKeyboard(it) }
                } else {
                    view?.let { hideKeyboard(it) }
                    t.keysKeyboard = true
                    t.keysShown = true
                    if (s == "editor") {
                        delay(800)
                        t.customizing = true
                    }
                }
            }
            // Groups inside groups, made as a person makes them.
            "groups" -> {
                dev.detour.android.core.Groups.moveGroup(VaultData.PERSONAL, "Staging", "Production")
                dev.detour.android.core.Groups.addGroup(VaultData.PERSONAL, "Lab / Firewalls / External")
                AppModel.reload()
            }
            "files" -> files(local ?: return)
            "sessions" -> {
                // The keyboard down before the files come in front, as leaving a terminal does.
                terminal(local ?: return)?.view?.let { hideKeyboard(it) }
                files(local)
                delay(1500)
                dev.detour.android.terminal.leaveTerminals(AppModel.terminals.lastOrNull())
                AppModel.tab = MainTab.Sessions
            }
            "tunnel-new" -> AppModel.tab = MainTab.Sessions
            "keys", "key", "key-soon", "key-future", "key-expired", "key-addcert", "key-import", "key-new" -> AppModel.tab = MainTab.Keys
            "snippets", "snippet-new" -> AppModel.tab = MainTab.Snippets
            "proxies", "proxy-add" -> AppModel.tab = MainTab.Proxies
            "teams", "team", "team-history", "team-rollback" -> AppModel.tab = MainTab.Teams
            "sync", "sync-setup", "sync-connect", "settings", "settings-theme", "settings-keyboard" -> AppModel.tab = MainTab.Settings
        }
        // The screen's own part (a sheet, a page, a scroll) once its data is read, then the
        // screenshot (scripts/screenshots.sh waits for this line).
        delay(3000)
        android.util.Log.i("DetourShots", "ready $s")
    }

    /** A terminal on the host, connected (its server's key taken as it is: the screenshots' own server). */
    private suspend fun terminal(host: Host): TerminalSession? {
        AppModel.open(host)
        val t = AppModel.terminals.lastOrNull() ?: return null
        for (i in 0 until 80) {
            when (val st = t.state) {
                is TerminalSession.State.Connected -> return t
                is TerminalSession.State.UnknownKey -> t.connect(trust = st.fingerprint)
                else -> {}
            }
            delay(250)
        }
        return t
    }

    private suspend fun files(host: Host) {
        AppModel.openFiles(host)
        val f = (AppModel.sessions.lastOrNull() as? OpenSession.Files)?.files ?: return
        for (i in 0 until 80) {
            when (val st = f.state) {
                is FilesSession.State.Ready -> return
                is FilesSession.State.UnknownKey -> f.open(trust = st.fingerprint)
                else -> {}
            }
            delay(250)
        }
    }
}
