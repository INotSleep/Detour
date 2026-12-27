package dev.detour.android.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.detour.android.core.Tags

/** Tags as text ("prod, api"), and those the vault has already to add or take off with a tap. */
@Composable
internal fun TagsCell(value: String, onChange: (String) -> Unit, placeholder: String, known: List<String>, onDone: () -> Unit = {}) {
    val haptic = LocalHapticFeedback.current
    val picked = Tags.parse(value)
    FieldCell(value, onChange, placeholder, plain = true, last = true, ime = ImeAction.Done, onDone = onDone)
    if (known.isNotEmpty()) {
        Row(
            Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(start = 16.dp, end = 16.dp, bottom = 11.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            for (tag in known) {
                val on = Tags.has(picked, tag)
                Text(
                    tag, color = if (on) Color.White else colors.label, fontSize = 15.sp, maxLines = 1,
                    modifier = Modifier.clip(RoundedCornerShape(8.dp)).background(if (on) colors.accent else colors.fill)
                        .clickable {
                            haptic.performHapticFeedback(HapticFeedbackType.SegmentTick)
                            onChange((if (on) picked.filterNot { Tags.has(listOf(it), tag) } else picked + tag).joinToString(", "))
                        }
                        .padding(horizontal = 12.dp, vertical = 6.dp),
                )
            }
        }
    }
}
