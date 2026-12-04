package dev.detour.android.terminal

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context

/** The system clipboard, for the terminal's copy and paste. */
object Clipboard {
    lateinit var context: Context

    private val manager get() = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager

    /** Copies, and says so (and taps lightly): a copy is otherwise invisible. */
    fun copy(text: String) {
        manager.setPrimaryClip(ClipData.newPlainText("Detour", text))
        dev.detour.android.ui.Hud.show(dev.detour.android.core.t("Copied"))
    }

    fun paste(): String? = manager.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString()

    /** A secret copied, and when it is to go. */
    private var secret: Pair<String, Long>? = null

    /**
     * Copies a secret (a recovery key, a pairing code): marked sensitive, so Android 13 and later
     * hide it from the clipboard's preview, and taken away after two minutes.
     */
    fun copySecret(text: String) {
        val clip = ClipData.newPlainText("Detour", text)
        clip.description.extras = android.os.PersistableBundle().apply { putBoolean("android.content.extra.IS_SENSITIVE", true) }
        manager.setPrimaryClip(clip)
        dev.detour.android.ui.Hud.show(dev.detour.android.core.t("Copied"))
        secret = text to System.currentTimeMillis() + 120_000
        android.os.Handler(android.os.Looper.getMainLooper()).postDelayed({ clearExpired() }, 120_500)
    }

    /**
     * Takes away a secret copied earlier once its time is up, unless something else was copied
     * since. In the background the clipboard can't be read: it is checked again on return.
     */
    fun clearExpired() {
        val (text, until) = secret ?: return
        if (System.currentTimeMillis() < until) return
        val now = runCatching { paste() }.getOrNull() ?: return
        secret = null
        if (now == text) {
            if (android.os.Build.VERSION.SDK_INT >= 28) manager.clearPrimaryClip() else manager.setPrimaryClip(ClipData.newPlainText("", ""))
        }
    }
}
