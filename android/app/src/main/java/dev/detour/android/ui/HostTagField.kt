package dev.detour.android.ui

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.detour.android.AppModel
import dev.detour.android.core.HostTags

/** Only complete the tag being typed. Focusing the field alone shows no choices. */
@Composable
internal fun HostTagField(value: TextFieldValue, onChange: (TextFieldValue) -> Unit, placeholder: String, vault: String? = null, modifier: Modifier = Modifier, onDone: () -> Unit) {
    var editing by remember { mutableStateOf<Int?>(null) }
    val reveal = remember { BringIntoViewRequester() }
    val choices = remember(value.text, editing, AppModel.vaults, vault) {
        val hosts = AppModel.vaults.asSequence().filter { vault == null || it.id == vault }.flatMap { it.hosts }
        editing?.let { HostTags.suggestions(value.text, it, hosts) }.orEmpty()
    }
    Column(Modifier.bringIntoViewRequester(reveal)) {
        BasicTextField(
            value, { next ->
                if (value.text != next.text) {
                    editing = next.text.take(next.selection.end).count { it == ',' }
                } else if (value.selection != next.selection) {
                    editing = null
                }
                onChange(next)
            },
            modifier = modifier.fillMaxWidth().heightIn(min = 44.dp).onFocusChanged { if (!it.isFocused) editing = null }
                .padding(horizontal = 16.dp, vertical = 11.dp),
            singleLine = true,
            textStyle = TextStyle(color = colors.label, fontSize = 17.sp),
            cursorBrush = SolidColor(colors.accent),
            keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false, imeAction = ImeAction.Done),
            keyboardActions = KeyboardActions(onDone = { onDone() }),
            decorationBox = { inner ->
                Box(contentAlignment = Alignment.CenterStart) {
                    if (value.text.isEmpty()) Text(placeholder, color = colors.tertiary, fontSize = 17.sp)
                    inner()
                }
            },
        )
        if (choices.isNotEmpty()) {
            LaunchedEffect(choices.size) { reveal.bringIntoView() }
            HorizontalDivider(Modifier.padding(start = 16.dp), thickness = 0.5.dp, color = colors.separator)
            choices.forEachIndexed { i, tag ->
                Cell(last = i == choices.lastIndex, onClick = {
                    val index = editing ?: return@Cell
                    val parts = value.text.split(',').map { it.trim() }
                    val prefix = (parts.take(index) + tag).joinToString(", ") + ", "
                    val text = prefix + parts.drop(index + 1).joinToString(", ")
                    editing = null
                    onChange(TextFieldValue(text, TextRange(prefix.length)))
                }) {
                    Text(tag, color = colors.accent, fontSize = 17.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
    }
}
