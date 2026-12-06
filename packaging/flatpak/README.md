# Flatpak

App ID `io.github.INotSleep.Detour`. Built from source without network: crates and npm packages
come from `cargo-sources.json` and `node-sources.json`, which must match `Cargo.lock` and
`package-lock.json` (`flathub.py check`, run by CI). Not on Flathub: CI builds
`Detour_X.Y.Z_x86_64.flatpak` on a `v*` tag and adds it to the release (`ci.yml`, job `flatpak`).

## Build from this checkout

Needs `flatpak` with Flathub added and the `org.flatpak.Builder` app.

```sh
cd packaging/flatpak
git clone --depth 1 https://github.com/flathub/shared-modules.git   # once (tray library)
flatpak run --filesystem=home org.flatpak.Builder --user --force-clean --install-deps-from=flathub \
  --repo=repo --install build io.github.INotSleep.Detour.yml
flatpak run io.github.INotSleep.Detour
flatpak run --command=flatpak-builder-lint org.flatpak.Builder manifest io.github.INotSleep.Detour.yml
flatpak run --command=flatpak-builder-lint org.flatpak.Builder repo repo
```

## After Cargo.lock or package-lock.json changes

```sh
git clone --depth 1 https://github.com/flatpak/flatpak-builder-tools.git ~/flatpak-builder-tools
pipx install ~/flatpak-builder-tools/node          # flatpak-node-generator; the cargo one needs aiohttp, tomlkit
python3 packaging/flatpak/flathub.py sources
```

## A release on Flathub (not done now)

1. Before tagging: `<release version="X.Y.Z" date="…">` in the metainfo, sources up to date.
2. After the tag is pushed: `python3 packaging/flatpak/flathub.py export vX.Y.Z <flathub checkout>`
   writes the manifest pinned to the tag's commit and the tag's sources into the checkout of
   https://github.com/flathub/io.github.INotSleep.Detour, then a PR there (Flathub builds it).

## In the sandbox

The app knows it from `FLATPAK_ID` and then:

- can't replace itself: instead of the updater it asks GitHub for the latest release and offers its
  `.flatpak` to download (Settings, Updates; a toast after start);
- opens files with the system's chooser (portal): no list of editors, no "Edit in";
- adds itself to AI clients (their configs are in the home folder) as
  `flatpak run --command=detour io.github.INotSleep.Detour mcp`;
- puts `detour` on the PATH as a script in `~/.local/bin` that runs the same (Settings, Command line);
  each call is a sandbox of its own, so the core can't tell its terminal and asks every time;
- keeps the core's socket and the tray icon in `$XDG_RUNTIME_DIR/app/io.github.INotSleep.Detour`,
  shared by all of the app's sandboxes.
