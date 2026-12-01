#!/usr/bin/env python3
"""Detour's Flatpak, kept in step with the code.

  flathub.py sources [--tools DIR]   cargo-sources.json and node-sources.json again, from
                                     Cargo.lock and package-lock.json (after either changes)
  flathub.py export TAG OUT          the files the Flathub repository holds for release TAG
                                     (vX.Y.Z, pushed): the manifest built from that tag's
                                     commit, the sources and shared-modules as a submodule

DIR is a checkout of https://github.com/flatpak/flatpak-builder-tools (default: $FLATPAK_BUILDER_TOOLS,
else ~/flatpak-builder-tools); its node generator must be installed (pipx install DIR/node).
"""
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
APP = "io.github.INotSleep.Detour"
REPO = "https://github.com/INotSleep/Detour.git"


def sources(tools: Path) -> None:
    cargo = tools / "cargo" / "flatpak-cargo-generator.py"
    subprocess.run([sys.executable, str(cargo), str(ROOT / "Cargo.lock"), "-o", str(HERE / "cargo-sources.json")], check=True)
    node = shutil.which("flatpak-node-generator") or sys.exit("flatpak-node-generator is not on the PATH: pipx install <flatpak-builder-tools>/node")
    subprocess.run([node, "npm", str(ROOT / "package-lock.json"), "-o", str(HERE / "node-sources.json")], check=True)


def export(tag: str, out: Path) -> None:
    version = tag.removeprefix("v")
    commit = subprocess.run(["git", "rev-parse", f"{tag}^{{commit}}"], cwd=ROOT, check=True, capture_output=True, text=True).stdout.strip()
    # The metainfo and sources must be the tag's, as Flathub builds them.
    show = lambda p: subprocess.run(["git", "show", f"{commit}:packaging/flatpak/{p}"], cwd=ROOT, check=True, capture_output=True, text=True).stdout
    if f'<release version="{version}"' not in show(f"{APP}.metainfo.xml"):
        sys.exit(f"the metainfo at {tag} has no <release version=\"{version}\">")
    manifest = show(f"{APP}.yml")
    git = (
        "      - type: git\n"
        f"        url: {REPO}\n"
        f"        tag: {tag}\n"
        f"        commit: {commit}\n"
    )
    manifest, n = re.subn(r"      # source:begin.*?      # source:end\n", lambda _: git, manifest, flags=re.S)
    if n != 1:
        sys.exit("the manifest has no source:begin / source:end block")
    out.mkdir(parents=True, exist_ok=True)
    (out / f"{APP}.yml").write_text(manifest, encoding="utf-8")
    for name in ("cargo-sources.json", "node-sources.json"):
        (out / name).write_text(show(name), encoding="utf-8")
    print(f"{out}: manifest at {tag} ({commit[:12]}) and its sources.")
    if not (out / "shared-modules").exists():
        print("Add shared-modules once: git submodule add https://github.com/flathub/shared-modules.git")


def main() -> None:
    args = sys.argv[1:]
    if args[:1] == ["sources"]:
        tools = Path(args[2]) if args[1:2] == ["--tools"] else Path(os.environ.get("FLATPAK_BUILDER_TOOLS", Path.home() / "flatpak-builder-tools"))
        sources(tools)
    elif args[:1] == ["export"] and len(args) == 3:
        export(args[1], Path(args[2]))
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
