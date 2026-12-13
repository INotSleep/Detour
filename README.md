<div align="center">

<img src="public/logo.svg" width="96" alt="Detour logo">

# Detour

**SSH client. Sync through Git or shared folders.**

Terminal, SFTP and tunnels on desktop and mobile. Hosts and credentials sync for yourself or your team,<br>
encrypted end to end and signed on every change. No Detour account.

[![CI](https://github.com/INotSleep/Detour/actions/workflows/ci.yml/badge.svg)](https://github.com/INotSleep/Detour/actions/workflows/ci.yml)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-6e9bff)](LICENSE)
![macOS | Windows | Linux | iOS | Android](https://img.shields.io/badge/macOS%20%7C%20Windows%20%7C%20Linux%20%7C%20iOS%20%7C%20Android-3ecf8e)
[![INotSleep/Detour MCP server](https://glama.ai/mcp/servers/INotSleep/Detour/badges/score.svg)](https://glama.ai/mcp/servers/INotSleep/Detour)

[**Download**](https://github.com/INotSleep/Detour/releases/latest) · [Website](https://detourssh.com) · [App Store](https://apps.apple.com/app/id6836001774) · [Android beta](#android-beta) · [Docs](https://detourssh.com/docs/) · [Discussions](https://github.com/INotSleep/Detour/discussions) · [Security design](docs/teams.md) · [Build from source](#build-from-source)

<img src="docs/images/demo.gif" alt="Connecting to a server, running commands, opening its files below the terminal and giving a teammate access to a host" width="100%">

</div>

## Features

- **Terminal.** Tabs, split panes, search, themes. Output that comes without colours gets them: the prompt, paths, addresses, sizes and status words. Copy and paste like your system terminal, or like Termius.
- **SFTP.** Files and whole folders with progress and cancel, permissions, a terminal in the current folder. A failed transfer never leaves a half-written file.
- **Tunnels.** Local (`-L`), remote (`-R`) and SOCKS (`-D`) forwarding.
- **Keys and certificates.** Ed25519 and RSA keys with passphrases, ssh-agent and agent forwarding, and OpenSSH user certificates: Detour logs in with a key's certificate and warns before it expires or when it doesn't let in the host's user.
- **Proxies.** Chains of jump hosts (`-J`), a jump host or proxy for a whole group of hosts, and saved proxies hosts go through: SOCKS5, HTTP, WireGuard (only for Detour, no system VPN) and VLESS over TCP or XHTTP with TLS, REALITY and Vision. From a `vless://` link or a `.conf` file.
- **Import.** `~/.ssh/config` with `Include`, patterns and `ProxyJump`, keys and `known_hosts`, and hosts from PuTTY, KiTTY, MobaXterm, SecureCRT, and the CSV export of Termius, Royal TS and Remote Desktop Manager.
- **All your devices.** Your vault syncs between them. A new device joins with a one-time code.
- **iPhone, iPad and Android.** [Detour SSH](https://apps.apple.com/app/id6836001774) on the App Store, and in [beta](#android-beta) on Google Play: the terminal with a key bar of your own, files over SFTP, keys, snippets, unlocking with Face ID or a fingerprint, sync and teams.
- **Teams.** Access per host, key and snippet, per person: a teammate sees the host and signs in with their own key or certificate, or also gets its shared password or key. Every change is in the history: who made it, from which device, every version of a host, key, snippet or tunnel, and a way back.
- **Command line.** `detour` does everything the app does, in a terminal and on servers without a desktop. [More](https://detourssh.com/docs/command-line/cli/)
- **AI agents.** Claude Code, Codex, Cursor and others work on your servers over MCP, only where and for as long as you allow, without ever seeing a password or key. [More](https://detourssh.com/docs/command-line/agents/)

<p>
  <img src="docs/images/hosts.png" alt="Hosts" width="49%">
  <img src="docs/images/access.png" alt="Team access per host and person" width="49%">
</p>

## Security

Detour treats the storage, the network and every other member's computer as hostile. There is no Detour server to trust or to breach.

| If | Then |
|---|---|
| your Git host or shared folder leaks | the attacker gets ciphertext. Names, addresses, logins, members and who can see what are encrypted. |
| the storage alters, reorders, hides or rolls back changes others have seen | every member's Detour detects it and says so. |
| a teammate's copy of Detour is modified | it still holds only the keys that teammate was given. Access is enforced by encryption, not by the app. |
| someone is removed from a team | the rest of the team moves to new keys. Nothing written afterwards is readable to them. |
| your laptop is stolen | the vault is sealed with your master password and locks itself when idle. |
| a server's host key changes | the connection stops before any password or key is sent. |
| a Detour ID is swapped on its way to an admin | the fingerprints you compare don't match. |
| someone publishes a fake update | the app refuses it: updates must carry the project's signature. |
| an AI agent goes further than asked | it reaches only the hosts and rights you allowed, for the time you chose, never sees a password or key, can't accept a new server key unless you allow it, and its files on your computer stay in a folder of its own. |
| the storage of your synced vault loses changes, or another device deletes many records at once | sync stops instead of taking that over, and the deletions wait until you confirm them here. |
| a host is pointed at another server | a server you've connected to must show the same key, or the connection stops before any password is sent. An AI agent can't point a host with a saved login elsewhere. |

**Built on** [age](https://age-encryption.org) (X25519, scrypt), ChaCha20-Poly1305, Ed25519 signatures and per-device hash chains, [russh](https://github.com/Eugeny/russh) and [rustls](https://github.com/rustls/rustls). No accounts, no telemetry.

The full design, including what cryptography can't protect against: [docs/teams.md](docs/teams.md).

## Teams

1. Create a team in a Git repository (any SSH or HTTPS remote) or in a shared folder (Syncthing, Dropbox, OneDrive, SMB).
2. Add a teammate by the Detour ID they send you, and pick what they can see.
3. They open the same repository or folder.

## Install

Installers for macOS, Windows and Linux are on the [Releases](https://github.com/INotSleep/Detour/releases/latest) page. Detour updates itself from there. They put the `detour` command line on your `PATH` too; for servers without a desktop, the release has it alone (`detour-cli-<version>-<system>`).

On macOS, Homebrew works too: `brew install --cask inotsleep/tap/detour`.

On Linux there's also a Flatpak in the release: `flatpak install --user Detour_<version>_x86_64.flatpak`. It doesn't update itself: install the next release's file the same way.

For iPhone and iPad, get [Detour SSH](https://apps.apple.com/app/id6836001774) from the App Store.

The interface is in English, Ukrainian, German, Spanish, Brazilian Portuguese, Simplified Chinese and Russian.

### Android beta

Detour for Android is in closed testing on Google Play. Google opens it to everyone only after at least 12 people have tested it for 14 days, so every tester counts:

1. Join the [Detour testers](https://groups.google.com/g/detour-ssh-testers) group with your Google account.
2. Open [play.google.com/apps/testing/dev.detour.android](https://play.google.com/apps/testing/dev.detour.android), tap **Become a tester**, then install Detour SSH from Google Play.
3. Keep it installed for the 14 days and use it as you normally would. Bugs and ideas go to [Issues](https://github.com/INotSleep/Detour/issues).

## Privacy

Detour sends nothing to anyone except the servers, repositories and folders you set up yourself, and GitHub releases when it checks for updates (this can be turned off in Settings).

## Build from source

Requirements: Node 20.19+ or 22.12+, Rust (stable), and the [Tauri prerequisites](https://tauri.app/start/prerequisites/) for your system.

```bash
npm install
npm run tauri dev        # the desktop app
npm run dev              # the UI alone in a browser, with demo data
cargo run -p detour-cli -- --help   # the command line
cargo test --workspace
```

<details>
<summary>Release builds</summary>

Release builds sign their update files with the updater key: set `TAURI_SIGNING_PRIVATE_KEY` (and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` if it has one), or build without update files:

```bash
npm run tauri build -- --config src-tauri/tauri.bundle.conf.json --config "{\"bundle\":{\"createUpdaterArtifacts\":false}}"
```

`tauri.bundle.conf.json` builds the command line (`scripts/sidecar.mjs`) and puts it into the installers, with the `PATH` set up on Windows (`src-tauri/windows/`).

CI builds the macOS and Linux installers and the command line archives for every `v*` tag into a draft release. The Windows ones are signed with a Certum code signing certificate in SimplySign, so they are built locally and added to that draft by `scripts/release-windows.ps1`. It then makes the MCP bundle (`detour-<version>.mcpb`, for Claude Desktop and the [MCP Registry](https://registry.modelcontextprotocol.io)) with `scripts/mcpb.py`, which also updates `server.json` for `mcp-publisher publish`.

</details>

How the code is laid out, and the rules it follows: [CONTRIBUTING.md](CONTRIBUTING.md).

## Contributing

Issues, translations and pull requests are welcome: [CONTRIBUTING.md](CONTRIBUTING.md) says how a change gets in and what it has to follow. AI coding agents have their instructions in [AGENTS.md](AGENTS.md).

## License

Detour is free software under the [GNU AGPL v3](LICENSE) with the additional terms in [NOTICE](NOTICE).

Use it anywhere, including at work, at no cost. Whoever distributes a modified version, or runs one as a network service, must publish its source under the same license, credit it as **Based on Detour** with a link to this repository, and must not call it Detour.
