# Contributing to Detour

Thank you for wanting to help. Detour keeps people's SSH keys and passwords and shares them with their team without a server in the middle, so a mistake can leak a key or lock someone out of their servers. Every pull request is reviewed closely, and this page is what it is reviewed against.

## Before you start

- **A bug fix or a small change:** open a pull request.
- **A new feature, a change to how something works or looks, anything about secrets or cryptography:** open an [issue](https://github.com/INotSleep/Detour/issues) or a [discussion](https://github.com/INotSleep/Detour/discussions) first and agree on what to build. A feature nobody discussed may be declined however well it is made. Before you start, check that nobody else has: an issue with an assignee is taken, and one labeled `in next` is done and waits for the release. Then say in it that you're on it.
- **A vulnerability:** report it [privately](https://github.com/INotSleep/Detour/security/advisories/new), never in an issue or a pull request. See [SECURITY.md](SECURITY.md).
- **A translation:** see [docs/translating.md](docs/translating.md).

## What a pull request needs

1. **One change.** One feature or one fix, on top of the current `next`, without conflicts, and opened against `next`: that's where the coming release is, `main` is the last one. Anything else you noticed goes in a pull request of its own.
2. **It follows the rules below:** security, the interface, all languages, the code.
3. **The checks pass** (see "Checking your work"). CI builds and tests on Linux, macOS and Windows once a maintainer approves the run for a first-time contributor; clippy and the phone apps are up to you.
4. **You ran it.** Use the change as a person would, in the built app or on the command line, on the systems you have. List them, and the systems it touches that you couldn't run; a maintainer checks those. Keep the pull request a draft until everything you could check is checked.
5. **Screenshots** of every changed screen at a real window size. Add a narrow split pane where the change can be in one, and a light and a dark theme when colors change.
6. **A description** from the [template](.github/pull_request_template.md): what changes for the person using Detour and why, how you tested it, and, for anything touching secrets, its threat model.

A pull request that doesn't meet these goes back with what to fix, and is closed if it stays that way.

## The project

```
crates/detour-core/    SSH, SFTP, vaults, team sync, cryptography. No UI, no Tauri.
crates/detour-ipc/     the protocol between the core process and its clients
crates/detour-daemon/  the core as a process: sessions, tunnels, sync, AI agents' access
crates/detour-cli/     the `detour` command line and the MCP server for agents
crates/detour-mobile/  the core inside the phone apps (UniFFI)
src-tauri/             desktop shell: the window, the tray, the link to the core process
src/                   desktop UI: React + TypeScript, xterm.js
  lib/api.ts           the only way the UI reaches the core
ios/                   iPhone and iPad app (SwiftUI, SwiftTerm), built with XcodeGen
android/               Android app (Jetpack Compose), made to look and behave like the iOS one
packaging/             Flatpak, AUR, the MCP bundle
docs/                  design of teams and sync, translating
```

These boundaries hold everywhere:

- `detour-core` never depends on Tauri, a UI or a platform. What the app can do, the core does, so the command line, agents and phones get it too.
- The desktop UI talks to the core only through `src/lib/api.ts`. It never reads vault files, keys or the network itself.
- On the desktop the core is a process of its own (`detour-daemon`); the window, the command line and agents are its clients. On phones the same core runs inside the app.
- A change to what the core does is considered for every client: the window, the command line, the MCP tools, iOS and Android. Say in the pull request which ones it leaves out.

The design of teams, encryption and sync is in [docs/teams.md](docs/teams.md). Read it before touching `crates/detour-core/src/team`, `personal.rs`, `store.rs`, or anything else that stores or moves secrets.

## Security and privacy

These are invariants. A change that weakens one is declined however useful it is.

- **Nothing outside the person's own device is trusted.** The storage (a Git host, a shared folder), the network and every other member's Detour may be hostile. Team permissions are enforced by who holds which key, never by a client refusing: assume a member runs a modified Detour.
- **Secrets stay secret.** Passwords, keys, tokens, decrypted vault contents and what is typed into or shown in a terminal never go into logs, error messages, URLs, crash reports or test fixtures. The log names a call and its error, never its arguments.
- **Access is exactly what was granted.** An agent's token, a trusted terminal or a team role does what its name says and nothing more. Before adding a capability, follow every way it can be reached (the window, the command line, MCP, any client of the core) and with which permission. A feature that needs more than an existing permission covers gets a permission of its own, and what it does is visible to the person. Agents' access lives in `crates/detour-core/src/tokens.rs` and `crates/detour-daemon/src/agents.rs`, trust of clients in `crates/detour-daemon/src/trust.rs`.
- **Verification is never skipped.** Host keys are checked before any password or key is sent, team logs' signatures and hash chains on every read, updates' signatures before installing. No temporary bypass, no fallback that succeeds silently.
- **Nothing leaves the device unasked.** Detour talks only to the servers, repositories, folders and drives the person set up, and to GitHub to look for updates (which can be turned off). No telemetry, no analytics, no network calls the person didn't ask for.
- **Formats are versioned.** Vault files, team logs (`FORMAT` in `team/log.rs`) and the protocol between the core and its clients (`detour_ipc::PROTOCOL`) are read by older and newer Detour on other devices. A change stays readable, or is a new version that older clients refuse cleanly.
- **New cryptography is a design change.** Use what is already there: age, ChaCha20-Poly1305, Ed25519, SHA-256, the platforms' keystores. A new way of storing, unlocking or sharing a secret comes with a threat model: what it protects against, what it doesn't, and how it compares to the master password.

## Interface

The interface is judged as the finished product, never as a prototype.

1. **The main action is obvious** and takes the fewest steps. Forms have sensible defaults. The keyboard works everywhere: Enter submits, Esc closes, quick connect is one shortcut away.
2. **Every action has a visible result.** Hover, pressed and focus states on everything clickable. Progress for whatever takes time. Success and errors are shown: a toast (`useToaster`) or an inline state, with the error in words (`errorText`). An error is never swallowed. Prefer undo to "are you sure?", and ask only before what can't be undone.
3. **No dead controls.** What doesn't work yet, or can't work where Detour runs (a platform, a sandbox), isn't shown.
4. **Text only where it does a job:** labels, values, states, errors, and what to do next. No subtitles explaining a feature, no descriptions of how encryption or sync works, no marketing; that belongs in the docs. No mock, demo, debug or placeholder markers anywhere, demo mode included.
5. **Consistent with what is there.** Build from the components in `src/components/ui.tsx` (Button, IconButton, Modal, Menu, Field, Switch). Colors come from the theme variables that every built-in and custom theme defines (`src/lib/themes.ts`, `src/styles.css`); a hard-coded color breaks someone's theme. New controls look like the ones already there.
6. **Shortcuts live in `src/lib/shortcuts.ts`.** People can change them, so code checks an action there instead of comparing keys, and menus and tooltips take their labels from it. In a terminal, Ctrl with a letter belongs to the program on the server; the app's terminal shortcuts use Ctrl+Shift (⌘ on macOS).
7. **Look at it everywhere it appears:** every changed screen at a real window size, in a narrow pane of a split tab where it can be in one (a terminal, a file browser), over other screens for dialogs, and in a light and a dark theme when colors change.

The phone apps follow the same rules with their platform's own controls. iOS and Android are kept alike: a change to one is made to the other, or the pull request says which one it leaves out.

## Text and languages

English is the reference. The languages are whatever folders and files exist in the places below.

- **Desktop:** `src/i18n/<lang>/<area>.ts`, one folder per language, every language with the same shape (the type checker compares them). Components read it with `useT()`, other code with `tr()`. Never hard-code text, and never keep translated text at module scope: the language can change while the app runs. Counts go through `plural()`.
- **Command line:** `crates/detour-cli/src/i18n/<lang>.rs`, listed in `LANGS` in `mod.rs`.
- **iOS:** `ios/Detour/Resources/<lang>.lproj/Localizable.strings`, with the English text as the key: Swift uses the English text and the file gives the translation.
- **Android has no string files of its own.** It uses the iOS files: the build copies every `ios/Detour/Resources/<lang>.lproj/Localizable.strings` into the app, and Kotlin calls `t("English text")` (`android/app/src/main/java/dev/detour/android/core/L10n.kt`). A text only Android uses goes into those same files, after the `/* Android */` line at the end of each, in every language. A new language is also listed in `android/app/src/main/res/xml/locales_config.xml`.
- **A new string goes into every language.** Where you can't translate it well, translate it as best you can and say in the pull request which languages need a native speaker.
- Keep product names, commands, file names and key names (Ctrl, Shift) as they are.

Adding a language: [docs/translating.md](docs/translating.md).

## Code

- **Fit the code around it.** Read the module before changing it, follow its patterns and names, reuse what exists before adding something.
- **Small, focused changes.** No reformatting, renames or refactoring the change doesn't need.
- **Comments say why**, in plain sentences, where the reason isn't obvious from the code: a decision, a constraint, a trap. Not what the next line does.
- **Errors are values the person can act on.** The core returns typed errors (`detour_core::Error`, `{ "kind": ... }` across the protocol); the UI turns them into words through i18n. Bad input from the network, a file or another client never panics.
- **The demo keeps working.** Every call in `src/lib/api.ts` has a stand-in for the browser demo (`real ? invoke(...) : ...`), so `npm run dev` shows the change with demo data.
- **Tests check behaviour.** A change to the core comes with a test that fails without it. Tests use temporary vaults and the test servers in `crates/detour-core/examples` (`test_server`, `git_http_server`), never real data.
- **Dependencies are a cost.** Fewer runtime dependencies is a goal (docs/teams.md, "Goals"). A new crate or npm package is justified in the pull request; a C library needs a strong reason. Any change to `Cargo.lock` or `package-lock.json` also regenerates the Flatpak sources: `python3 packaging/flatpak/flathub.py sources`.
- **Versions are the maintainer's.** Don't change the version in `Cargo.toml`, `package.json`, `tauri.conf.json`, `ios/project.yml` or `android/app/build.gradle.kts`: it's raised at release.
- **Commits** say what changed for the person using Detour and why, not which files were touched.

## Checking your work

```bash
npm ci
npm run build                                 # the type check and the UI build, as CI does
cargo test --workspace                        # needs OpenSSH's sftp-server for the SFTP tests
cargo clippy --workspace --all-targets        # no new warnings
npm run dev                                   # the UI in a browser with demo data
DETOUR_DATA_DIR="$(mktemp -d)" npm run tauri dev   # the desktop app with a vault of its own
```

- **Keep your own Detour out of it.** Without `DETOUR_DATA_DIR` a development build hands over to the installed Detour or opens your real vault, and its core can replace the installed one. Test against test servers, not your own.
- **A passing build is not a working feature.** Use the change as a person would.
- Code for one platform (Windows, macOS, Linux, iOS, Android, a sandbox like Flatpak) is checked there, or the pull request says it wasn't.

## AI assistants

Using one is fine, and [AGENTS.md](AGENTS.md) tells it how to work here. Submitting its output unread is not.

- You read and understand every line, and you answer review comments yourself.
- You build and run the change as above. An assistant saying it works is not a test.
- The description says an assistant was used and what you checked by hand.

Large generated pull requests that were never run are closed without a detailed review.

## Review

Expect questions and requests for changes; push them to the same branch. Once it's merged, it ships in the next release.

## License

Contributions are published under the project's license: the [GNU AGPL v3](LICENSE) with the terms in [NOTICE](NOTICE), which include a permission to distribute Detour through app stores such as the App Store and Google Play.

Before your first pull request is merged, you sign the [CLA](CLA.md): the CLA check asks for it in the pull request.

How Detour is used: [the documentation](https://detourssh.com/docs/).
