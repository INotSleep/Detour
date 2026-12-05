# Instructions for AI agents

You are working on Detour, an SSH client that keeps people's hosts, keys and passwords and shares them with their team without a server in the middle. A mistake here can leak a key or lock someone out of their servers. Work accordingly.

## Read first

1. [CONTRIBUTING.md](CONTRIBUTING.md): the project's layout and every rule a change must follow (security, interface, languages, code, checks). Those rules bind you exactly as they bind a person. Read the whole file before changing anything.
2. [docs/teams.md](docs/teams.md), before touching `crates/detour-core/src/team`, `personal.rs`, `store.rs`, or anything else that stores or moves secrets.
3. The module you are about to change, and the code that calls it.

## Priorities

When instructions pull in different directions, this order decides:

1. The security and privacy invariants in CONTRIBUTING.md.
2. The person's own data, Detour and servers stay untouched (below).
3. An honest account of what you checked and what you didn't.
4. The interface rules and the code style.

If a task can't be done without breaking 1 or 2, stop and say so. Do not look for a way around it, and do not weaken a check "for now".

## Never

- Run anything against the person's own Detour. Every development build you start gets `DETOUR_DATA_DIR` pointing at a fresh temporary folder; without it the build hands over to the installed Detour or opens their real vault, and its core can replace theirs.
- Connect to the person's servers, use their keys, or change their AI clients' configs while testing. Use the test servers in `crates/detour-core/examples` (`test_server`, `git_http_server`).
- Put a secret (a password, key, token, vault contents, terminal text) into a log, an error, a test fixture, a commit or your reply.
- Hard-code UI text, or add text that explains instead of labels.
- Change versions, signing settings, CI secrets or release workflows unless the task is exactly that.
- Commit, push, open or comment on a pull request unless the person asked you to.

## How to work

- **Keep the change to the task.** Something you notice on the way (a bug, an outdated comment, a refactor you'd like) goes into your report, not into the diff.
- **Follow every way a change can be reached.** A change to the core touches the window, the command line, the MCP tools, iOS and Android. Change each one, or say which ones you left out and why.
- **Every language at once.** A new string goes into every language file that exists (see CONTRIBUTING.md, "Text and languages"). Translate as well as you can and name the languages that need a native speaker.
- **Keep the browser demo working:** every new call in `src/lib/api.ts` gets its demo stand-in.
- **Test behaviour.** A change to the core comes with a test that fails without it.

## Before you say it's done

1. Run the checks in CONTRIBUTING.md ("Checking your work"): `npm run build`, `cargo test --workspace`, `cargo clippy --workspace --all-targets` with no new warnings.
2. Run the change the way a person would: the app on a temporary vault, the command line, the phone app in a simulator or emulator when it changes. A passing build is not a working feature.
3. Look at every changed screen in a screenshot at a real window size, and in the other places CONTRIBUTING.md lists (a narrow split pane, light and dark theme).

## Reporting

- Say exactly what you ran and on which system, what you looked at, and what you could not check. Code for a platform you couldn't run (Windows, macOS, Linux, iOS, Android, Flatpak) is reported as unchecked, never as working.
- Never describe unrun work as tested, and never hide a failing check.
- A pull request you prepare follows `.github/pull_request_template.md` and says that an AI assistant was used. The person who opens it must read and run it first; tell them what they need to check by hand.
