package dev.detour.android.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.DialogProperties
import dev.detour.android.AppModel
import dev.detour.android.core.Core
import dev.detour.android.core.bool
import dev.detour.android.core.list
import dev.detour.android.core.obj
import dev.detour.android.core.str
import dev.detour.android.core.t
import kotlinx.coroutines.launch

/** What a server asks while a login to it goes on (a code), or that it waits (an approval elsewhere). */
data class LoginStep(val id: Long, val label: String, val login: String, val text: String, val prompts: List<Prompt>, val again: Boolean) {
    /** `above`: the lines over the one that names the field (a menu of ways to confirm). */
    data class Prompt(val label: String, val above: String, val echo: Boolean)
}

/** The steps of logins that go on, oldest first (`login.step` and `login.over` of the core). */
object LoginSteps {
    val list = mutableStateListOf<LoginStep>()

    fun event(name: String, data: Map<String, Any?>) {
        val id = (data["id"] as? Number)?.toLong() ?: return
        val at = list.indexOfFirst { it.id == id }
        if (name == "login.over") {
            if (at >= 0) list.removeAt(at)
            return
        }
        val prompts = data["prompts"].list().map { it.obj() }.map { p ->
            val lines = (p.str("text") ?: "").split("\n")
            LoginStep.Prompt(lines.last().trimEnd().trimEnd(':', '：'), lines.dropLast(1).joinToString("\n").trim(), p.bool("echo") == true)
        }
        val step = LoginStep(id, data.str("label") ?: "", "${data.str("user")}@${data.str("address")}", data.str("text") ?: "", prompts, data.bool("again") == true)
        if (at >= 0) list[at] = step else list.add(step)
    }

    /** What the person typed, one answer for each prompt; null gives the login up. */
    fun answer(step: LoginStep, answers: List<String>?) {
        AppModel.scope.launch { runCatching { Core.call("login_answer", mapOf("id" to step.id, "answers" to answers)) } }
    }
}

@Composable
fun LoginStepDialog(step: LoginStep) {
    var values by remember(step) { mutableStateOf(step.prompts.map { "" }) }
    var sent by remember(step) { mutableStateOf(false) }
    // Whether anything was typed in this login: then what it waits for is the answer's check.
    var typed by remember(step.id) { mutableStateOf(false) }
    val asks = step.prompts.isNotEmpty() && !sent
    val focus = remember { FocusRequester() }
    LaunchedEffect(step, asks) { if (asks) runCatching { focus.requestFocus() } }

    fun answer() {
        if (!asks || values.none { it.isNotEmpty() }) return
        sent = true
        typed = true
        LoginSteps.answer(step, values)
    }

    val said = (listOf(step.text) + step.prompts.map { it.above }).filter { it.isNotEmpty() }.joinToString("\n\n")
    AlertDialog(
        // A tap beside it doesn't throw away a code half typed, or a login being confirmed in another app.
        properties = DialogProperties(dismissOnClickOutside = false),
        onDismissRequest = { LoginSteps.answer(step, null) },
        title = { Text(step.label) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(step.login, fontFamily = FontFamily.Monospace, fontSize = 13.sp, color = colors.secondary)
                if (said.isNotEmpty()) Text(said, Modifier.heightIn(max = 180.dp).verticalScroll(rememberScrollState()), fontSize = 15.sp)
                if (asks) {
                    step.prompts.forEachIndexed { i, p ->
                        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text(p.label, fontSize = 13.sp, color = colors.secondary)
                            Field(
                                values[i], { v -> values = values.mapIndexed { k, old -> if (k == i) v else old } }, "",
                                if (i == 0) Modifier.focusRequester(focus) else Modifier,
                                secure = !p.echo, plain = true, mono = true, fill = colors.background,
                                ime = if (i == step.prompts.lastIndex) ImeAction.Go else ImeAction.Next, onDone = { if (i == step.prompts.lastIndex) answer() },
                            )
                        }
                    }
                    if (step.again) Text(t("Not accepted, try again"), fontSize = 13.sp, color = colors.red)
                } else {
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                        CircularProgressIndicator(Modifier.size(20.dp), color = colors.accent, strokeWidth = 2.dp)
                        Text(t(if (typed) "Checking…" else "Approve the login in your authenticator app"), fontSize = 15.sp)
                    }
                }
            }
        },
        confirmButton = { if (step.prompts.isNotEmpty()) TextButton({ answer() }, enabled = asks && values.any { it.isNotEmpty() }) { Text(t("Connect")) } },
        dismissButton = { TextButton({ LoginSteps.answer(step, null) }) { Text(t("Cancel")) } },
    )
}
