//! The fonts of this computer a terminal can use: the ones whose characters are all as wide.

use detour_core::{Error, Result};

/// Fonts made for terminals and code that don't say they are of one width: a Nerd Font's icons
/// are wider than its letters, which is all it takes.
fn named_for_code(family: &str) -> bool {
    let words: Vec<String> = family.split(|c: char| !c.is_alphanumeric()).map(str::to_lowercase).collect();
    words.iter().any(|w| ["mono", "code", "nerd", "nf", "nfm", "console", "powerline"].contains(&w.as_str()))
}

/// Of one width too, but with no letters (Linux lists them).
const NO_LETTERS: [&str; 2] = ["Emoji", "SignWriting"];

/// Windows lists a family's weights as families of their own.
const WEIGHTS: [&str; 9] = ["Thin", "ExtraLight", "Light", "SemiLight", "Retina", "Medium", "SemiBold", "ExtraBold", "Black"];

/// Sorted, each once and not once more for each weight; without hidden ones, those a style sheet couldn't name and those with no letters.
fn tidy(families: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = families.into_iter().filter(|f| !f.is_empty() && f.len() <= 128 && !f.starts_with(['@', '.']) && !f.contains(['"', '\\']) && !f.chars().any(char::is_control) && !NO_LETTERS.iter().any(|n| f.contains(n))).collect();
    out.sort_by_key(|f| f.to_lowercase());
    out.dedup();
    let all = out.clone();
    out.retain(|f| !f.rsplit_once(' ').is_some_and(|(family, weight)| WEIGHTS.contains(&weight) && all.iter().any(|a| a == family)));
    out
}

/// The families a terminal can use. On Linux and macOS the toolkit is asked, on its own thread.
#[tauri::command]
pub async fn terminal_fonts<R: tauri::Runtime>(app: tauri::AppHandle<R>) -> Result<Vec<String>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let failed = |message: String| Error::Internal { message };
    app.run_on_main_thread(move || drop(tx.send(families()))).map_err(|e| failed(e.to_string()))?;
    rx.await.map(tidy).map_err(|e| failed(e.to_string()))
}

#[cfg(windows)]
fn families() -> Vec<String> {
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::Graphics::Gdi::{DEFAULT_CHARSET, EnumFontFamiliesExW, FIXED_PITCH, GetDC, LOGFONTW, ReleaseDC, TEXTMETRICW, TRUETYPE_FONTTYPE};

    /// Called with each font: keeps the outline ones of one width.
    unsafe extern "system" fn each(font: *const LOGFONTW, _: *const TEXTMETRICW, kind: u32, out: LPARAM) -> i32 {
        // SAFETY: Windows passes a font that is there for the call, and `out` is the list below.
        let (font, out) = unsafe { (&*font, &mut *(out.0 as *mut Vec<String>)) };
        let len = font.lfFaceName.iter().position(|&c| c == 0).unwrap_or(font.lfFaceName.len());
        let name = String::from_utf16_lossy(&font.lfFaceName[..len]);
        if kind & TRUETYPE_FONTTYPE != 0 && (font.lfPitchAndFamily & 3 == FIXED_PITCH.0 || named_for_code(&name)) {
            out.push(name);
        }
        1
    }

    let mut out: Vec<String> = Vec::new();
    let all = LOGFONTW { lfCharSet: DEFAULT_CHARSET, ..Default::default() };
    // SAFETY: the list outlives the call, which is over when it returns; the screen's context is given back.
    unsafe {
        let screen = GetDC(None);
        EnumFontFamiliesExW(screen, &all, Some(each), LPARAM(&raw mut out as isize), 0);
        ReleaseDC(None, screen);
    }
    out
}

#[cfg(target_os = "macos")]
fn families() -> Vec<String> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSFont, NSFontManager, NSFontTraitMask};

    let Some(main) = MainThreadMarker::new() else { return Vec::new() };
    let fonts = NSFontManager::sharedFontManager(main);
    let fixed = fonts.availableFontNamesWithTraits(NSFontTraitMask::FixedPitchFontMask);
    let fixed = fixed.iter().flat_map(|f| f.iter().filter_map(|n| NSFont::fontWithName_size(&n, 12.0)?.familyName().map(|f| f.to_string())).collect::<Vec<_>>());
    let named = fonts.availableFontFamilies().iter().map(|f| f.to_string()).filter(|f| named_for_code(f)).collect::<Vec<_>>();
    fixed.chain(named).collect()
}

#[cfg(target_os = "linux")]
fn families() -> Vec<String> {
    use gtk::pango::prelude::*;

    let Some(screen) = gtk::gdk::Screen::default() else { return Vec::new() };
    let fonts = gtk::gdk::pango_context_get_for_screen(&screen).map(|c| c.list_families()).unwrap_or_default();
    fonts.iter().filter(|f| f.is_monospace() || named_for_code(&f.name())).map(|f| f.name().to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fonts_for_code_by_their_names() {
        for f in ["CaskaydiaCove Nerd Font", "FiraCode NF", "Hack NFM", "Source Code Pro", "DejaVu Sans Mono for Powerline", "Lucida Console"] {
            assert!(named_for_code(f), "{f}");
        }
        for f in ["Arial", "Monotype Corsiva", "Codec Pro", "Monaco"] {
            assert!(!named_for_code(f), "{f}");
        }
    }

    #[test]
    fn names_are_sorted_and_usable() {
        let l = ["b", "@MS Gothic", "A", "b", ".SF NS Mono", "x\"y", "", "Noto Color Emoji"];
        assert_eq!(tidy(l.map(String::from)), ["A", "b"]);
        let l = ["Cascadia Mono Light", "Cascadia Mono", "Input Light"];
        assert_eq!(tidy(l.map(String::from)), ["Cascadia Mono", "Input Light"]);
    }

    #[cfg(windows)]
    #[test]
    fn windows_has_its_own() {
        let l = tidy(families());
        assert!(l.iter().any(|f| f == "Consolas") && l.iter().any(|f| f == "Courier New"), "{l:?}");
        assert!(!l.iter().any(|f| f == "Arial" || f == "Segoe UI"), "{l:?}");
    }
}
