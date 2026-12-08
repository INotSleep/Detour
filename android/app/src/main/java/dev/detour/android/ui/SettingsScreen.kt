package dev.detour.android.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Article
import androidx.compose.material.icons.outlined.Keyboard
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.StarOutline
import androidx.compose.material.icons.outlined.FavoriteBorder
import androidx.compose.material.icons.outlined.Sync
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.detour.android.AppModel
import dev.detour.android.MainTab
import dev.detour.android.core.Biometry
import dev.detour.android.core.Core
import dev.detour.android.core.t
import dev.detour.android.keys.KeyboardEditor
import dev.detour.android.terminal.AppAppearance
import dev.detour.android.terminal.TerminalSettings
import kotlinx.coroutines.launch

private enum class SettingsPage { AppTheme, TerminalTheme, Keyboard, Sync }

/** Settings: the app's and the terminal's look, the keyboard, sync, the fingerprint and locking. */
@Composable
fun SettingsScreen() {
    var page by remember {
        mutableStateOf(
            when (dev.detour.android.Shots.screen) {
                "settings-theme" -> SettingsPage.AppTheme
                "settings-keyboard" -> SettingsPage.Keyboard
                "sync", "sync-setup", "sync-connect" -> SettingsPage.Sync
                else -> null
            }
        )
    }
    var biometry by remember { mutableStateOf(Biometry.isSaved) }
    var askPassword by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var sharingLog by remember { mutableStateOf(false) }
    var logError by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val active = AppModel.tab == MainTab.Settings
    val version = remember { runCatching { context.packageManager.getPackageInfo(context.packageName, 0).versionName }.getOrNull() ?: "" }
    val asSystem = t("As the system")
    val asApp = t("As the app")

    // Turned on from the offer after unlocking, meanwhile.
    LaunchedEffect(active, AppModel.offerBiometry) { biometry = Biometry.isSaved }

    fun turnOn(pw: String) = scope.launch {
        try {
            // Checked by the core before it is kept.
            Core.call("vault_unlock", mapOf("masterPassword" to pw))
            biometry = Biometry.save(pw)
            error = if (biometry) null else t("Couldn't save it on this device")
        } catch (_: Exception) {
            error = t("Wrong master password")
        }
    }

    Box(Modifier.fillMaxSize()) {
        LazyColumn(Modifier.fillMaxSize()) {
            item { LargeTitle(t("Settings")) }
            section(t("Appearance"), key = "appearance") {
                ChevronCell(t("App theme"), themeName(AppAppearance.themeId, asSystem)) { page = SettingsPage.AppTheme }
                ToggleCell(t("Haptic feedback"), dev.detour.android.core.Haptics.enabled, last = true) { dev.detour.android.core.Haptics.set(it) }
            }
            section(t("Terminal"), key = "terminal") {
                ChevronCell(t("Theme"), themeName(TerminalSettings.themeId, asApp)) { page = SettingsPage.TerminalTheme }
                Cell(padding = 6.dp) {
                    Text(t("Font size"), color = colors.label, fontSize = 17.sp, modifier = Modifier.weight(1f))
                    Text("${TerminalSettings.fontSize.toInt()}", color = colors.secondary, fontSize = 17.sp)
                    Spacer(Modifier.width(12.dp))
                    Stepper(
                        TerminalSettings.fontSize > TerminalSettings.MIN_FONT, TerminalSettings.fontSize < TerminalSettings.MAX_FONT,
                        { TerminalSettings.fontSize -= 1 }, { TerminalSettings.fontSize += 1 },
                    )
                }
                ChevronCell(t("Keyboard"), icon = Icons.Outlined.Keyboard, last = true) { page = SettingsPage.Keyboard }
            }
            section(key = "sync") {
                ChevronCell(t("Sync"), if (AppModel.sync?.enabled == true) t("On") else t("Off"), icon = Icons.Outlined.Sync, last = true) { page = SettingsPage.Sync }
            }
            section(key = "lock") {
                if (Biometry.available) {
                    ToggleCell(t("Unlock with %@", Biometry.name), biometry, last = false) { on ->
                        if (on) askPassword = true else { Biometry.delete(); biometry = false }
                    }
                    error?.let { ErrorCell(it, last = false) }
                }
                PickCell(
                    t("Lock in the background"), AppModel.lockAfterMinutes,
                    listOf(1 to t("After 1 minute"), 5 to t("After 5 minutes"), 15 to t("After 15 minutes"), 60 to t("After 1 hour"), 0 to t("Never")),
                ) { AppModel.setLockAfter(it) }
                ButtonCell(t("Lock"), icon = Icons.Outlined.Lock, last = true) { scope.launch { AppModel.lock() } }
            }
            section(key = "version") {
                ValueCell(t("Version"), version)
                ButtonCell(t("Share log"), icon = Icons.AutoMirrored.Outlined.Article, busy = sharingLog) {
                    sharingLog = true
                    scope.launch {
                        logError = runCatching { shareLog(context, version) }.exceptionOrNull()?.let { dev.detour.android.core.coreErrorText(it) }
                        sharingLog = false
                    }
                }
                logError?.let { ErrorCell(it, last = false) }
                // A quiet way to help: no prompt, just these rows. Rating only where it can be done:
                // installed from Google Play.
                val fromPlay = remember { installedFromPlay(context) }
                ButtonCell(t("Star on GitHub"), icon = Icons.Outlined.StarOutline, last = !fromPlay) { open(context, "https://github.com/INotSleep/Detour") }
                if (fromPlay) ButtonCell(t("Rate Detour"), icon = Icons.Outlined.FavoriteBorder, last = true) { open(context, "market://details?id=${context.packageName}") }
            }
            item { Spacer(Modifier.height(40.dp)) }
        }
        TitleBar()

        BackHandler(active && page != null) { page = null }
        Pushed(page) { p ->
            when (p) {
                SettingsPage.AppTheme -> ThemePickerPage(t("App theme"), AppAppearance.themeId, asSystem, t("Settings"), { page = null }) { AppAppearance.themeId = it }
                SettingsPage.TerminalTheme -> ThemePickerPage(t("Terminal theme"), TerminalSettings.themeId, asApp, t("Settings"), { page = null }) { TerminalSettings.themeId = it }
                SettingsPage.Keyboard -> Box(Modifier.fillMaxSize().background(colors.background)) { KeyboardEditor { page = null } }
                SettingsPage.Sync -> SyncPage(t("Settings")) { page = null }
            }
        }
    }

    if (askPassword) PasswordDialog({ askPassword = false }) { askPassword = false; turnOn(it) }
}

/** The master password asked again, to keep it behind the fingerprint. */
@Composable
private fun PasswordDialog(dismiss: () -> Unit, done: (String) -> Unit) {
    var password by remember { mutableStateOf("") }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
    AlertDialog(
        onDismissRequest = dismiss,
        title = { Text(t("Master password")) },
        text = {
            Field(password, { password = it }, t("Master password"), secure = true, modifier = Modifier.focusRequester(focus), ime = ImeAction.Go, onDone = { if (password.isNotEmpty()) done(password) })
        },
        confirmButton = { TextButton({ done(password) }, enabled = password.isNotEmpty()) { Text(t("Turn on")) } },
        dismissButton = { TextButton(dismiss) { Text(t("Cancel")) } },
        // The field is drawn on the cell colour.
        containerColor = colors.background,
        titleContentColor = colors.label,
    )
}

/** Installed through Google Play (so it can be rated there). */
private fun installedFromPlay(context: android.content.Context): Boolean = runCatching {
    val pm = context.packageManager
    val installer = if (android.os.Build.VERSION.SDK_INT >= 30) pm.getInstallSourceInfo(context.packageName).installingPackageName
    else @Suppress("DEPRECATION") pm.getInstallerPackageName(context.packageName)
    installer == "com.android.vending"
}.getOrDefault(false)

private fun open(context: android.content.Context, url: String) {
    runCatching {
        context.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(url)).addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK))
    }
}

/**
 * Hands the core's log to another app (mail, a messenger) as a file, with this app's version and
 * the phone it runs on first: what a bug report needs, and never a secret (the log holds none).
 */
private suspend fun shareLog(context: android.content.Context, version: String) {
    val log = Core.call("log_tail", mapOf("bytes" to 1024 * 1024)).let { (it as? Map<*, *>)?.get("text") as? String } ?: ""
    val head = "Detour for Android $version, ${android.os.Build.MANUFACTURER} ${android.os.Build.MODEL}, Android ${android.os.Build.VERSION.RELEASE} (API ${android.os.Build.VERSION.SDK_INT})\n\n"
    val file = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
        java.io.File(context.cacheDir, "shared").apply { mkdirs() }.resolve("detour-log.txt").apply { writeText(head + log) }
    }
    val uri = androidx.core.content.FileProvider.getUriForFile(context, "${context.packageName}.files", file)
    val send = android.content.Intent(android.content.Intent.ACTION_SEND)
        .setType("text/plain")
        .putExtra(android.content.Intent.EXTRA_STREAM, uri)
        .putExtra(android.content.Intent.EXTRA_SUBJECT, t("Detour log"))
        .addFlags(android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION)
    context.startActivity(android.content.Intent.createChooser(send, null).addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK))
}
