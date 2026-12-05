# Translating Detour

A language is a set of files of its own in three places: the desktop app, the command line, and the phone apps (Android reads the iPhone app's files). The languages Detour has are the folders in `src/i18n/`. English is the reference. For the desktop app and the command line, the build checks that a translation has every text English has; the phone apps' files aren't checked, so compare them with another language's by hand.

## Adding a language

Pick its code: the language (`fr`, `ja`), with the region only when it matters (`pt` is Brazilian Portuguese here).

### Desktop app: `src/i18n/<code>/`

1. Copy `src/i18n/en/` to `src/i18n/<code>/`.
2. In each area file, change the top to `import type en from "../en/<area>";` and `const <code>: typeof en = { ... }`, then translate the values. Keys, nesting and the arguments of texts that are functions stay as they are.
3. Counts use `plural(n, { ... })` from `src/i18n/plural.ts`. If your language isn't there, add a function to it that asks for the forms of your language's CLDR plural rules (`one`, `few`, `many`, `other`...; see the [CLDR plural rules](https://www.unicode.org/cldr/charts/latest/supplemental/language_plural_rules.html)), and import it as `plural`.
4. In `index.ts`, set `meta`: the language's own name and its locale for dates and numbers (`{ name: "Français", locale: "fr-FR" }`).
5. Run `npm run build`: it names every text your folder is missing.

The app finds the folder by itself: the language appears in **Settings → Language**, and **System** picks it for people whose system language it is.

### Command line: `crates/detour-cli/src/i18n/<code>.rs`

1. Copy `en.rs` to `<code>.rs` and translate the values. The `help` and `errors` tables keep English's keys on the left.
2. In `mod.rs`, add `mod <code>;` and an entry in `LANGS` with the locale prefix (`("fr", &fr::LANG)`).
3. `cargo test -p detour-cli` checks that the tables have every key.

### iPhone, iPad and Android: `ios/Detour/Resources/<code>.lproj/`

1. Copy `ru.lproj/Localizable.strings` and `InfoPlist.strings`, and translate the right-hand side (the English text is the key on the left). Apple's codes name the folder: `pt-BR`, `zh-Hans`.
2. Add the code to `CFBundleLocalizations` in `ios/project.yml`.
3. The Android app copies these folders when it is built and reads them as they are; its own texts are at the end of each file, under `/* Android */`, and are translated the same way.
4. Add the language to `android/app/src/main/res/xml/locales_config.xml`, so Android offers it in the app's language setting.

## Style

- Short, as in English. Buttons say what they do.
- No long dashes (— or –): the app's font draws them too narrow. Use a colon, parentheses or a plain hyphen.
- Leave as they are: Detour, SSH, SFTP, product names, commands and their options, file names, key names (Ctrl, Shift).
- Texts in `${...}`, `%@`, `{}` are filled in by the app: keep them, in the order your language needs.

## Seeing it on the phones

Debug builds of the phone apps can photograph every screen with sample data (hosts, keys with certificates in each state, a team with members and history), in any language, light or dark, so a translation or a UI change can be looked over in one go.

- **iOS** (on a Mac, with Xcode): `ios/scripts/build-core.sh release`, `cd ios && xcodegen`, then `DETOUR_SHOT_SCREENS=all DETOUR_SHOT_LANG=<code> DETOUR_SHOT_APPEARANCE=light ios/scripts/screenshots.sh`. The images land in `ios/build/screenshots/`. Without a Mac, run the iOS workflow by hand: `gh workflow run ios.yml --ref <branch> -f screenshots=true -f screens=all -f language=<code> -f appearance=dark`; the images are its artifact `Detour-ios-screenshots`.
- **Android** (with an emulator running): `android/scripts/build-core.sh release x86_64`, `cd android && ./gradlew assembleDebug`, then `DETOUR_SHOT_SCREENS=all DETOUR_SHOT_LANG=<code> DETOUR_SHOT_APPEARANCE=light android/scripts/screenshots.sh <emulator serial>`. The images land in `android/build/screenshots/`.

Leaving `DETOUR_SHOT_SCREENS` empty takes the store's five screens; a list of names takes those (the names are in each script). Light or dark is `dark` when not given.
