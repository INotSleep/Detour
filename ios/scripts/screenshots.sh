#!/bin/bash
# Screenshots from the simulator (a 6.9" iPhone, a 13" iPad, an iPhone Duo): the debug app fills a vault of
# its own with sample hosts, keys and a team (`-shot`, see App/Shots.swift) and opens each
# screen; the terminal and the files are real, over SSH to this Mac. Needs the core built and
# the project made (build-core.sh, xcodegen). Out: build/screenshots/<device>-<n>-<screen>.png
#
#   DETOUR_SHOT_SCREENS  the App Store screens when empty; `all` for every screen (to look the
#                        whole UI over), or names from the list below
#   DETOUR_SHOT_LANG     en (default), ru, uk, de, es, pt-BR, zh-Hans
#   DETOUR_SHOT_APPEARANCE  dark (default) or light
#   DETOUR_SHOT_DEVICES  which of iphone, ipad, duo (default: all there are)
#
# The iPhone Duo has two displays, and simctl can't fold it: the one that is lit as it starts is
# shot, outer (1398 x 2034) or inner (2007 x 2853, or lying on its side).
#
# In CI: the iOS workflow run by hand with `screenshots` (and `screens`, `language`,
# `appearance`); the images are its artifact Detour-ios-screenshots.
set -euo pipefail
cd "$(dirname "$0")/.."
out="$PWD/build/screenshots"
rm -rf "$out"
mkdir -p "$out"

# SSH on this Mac for a user of its own (a tidy home, a short prompt), with a key only the app gets.
sudo launchctl load -w /System/Library/LaunchDaemons/ssh.plist 2>/dev/null || sudo systemsetup -f -setremotelogin on
key="$PWD/build/shot_key"
rm -f "$key" "$key.pub"
ssh-keygen -q -t ed25519 -N '' -C detour-screenshots -f "$key"
user=deploy
home=/Users/$user
sudo sysadminctl -addUser "$user" -fullName Deploy -password "$(uuidgen)" -home "$home" -shell /bin/zsh
sudo createhomedir -c -u "$user" > /dev/null 2>&1 || true
sudo dseditgroup -o edit -a "$user" -t user com.apple.access_ssh 2>/dev/null || true
sudo mkdir -p "$home/.ssh" "$home/app/releases" "$home/logs" "$home/backups"
sudo cp "$key.pub" "$home/.ssh/authorized_keys"
echo "PROMPT='%n@build-mac:%~\$ '" | sudo tee "$home/.zshrc" > /dev/null
sudo tee "$home/logs/app.log" > /dev/null <<'LOG'
09:40:02 INFO  deploy started v2.14.0
09:40:05 INFO  GET /health 200 4ms
09:40:07 WARN  slow query 412ms
09:40:09 INFO  POST /api/login 200 38ms
09:40:11 ERROR GET /api/report 500 1.2s
09:40:12 INFO  db 10.0.2.5:5432 ok
09:40:14 INFO  deploy finished
LOG
sudo tee "$home/app/docker-compose.yml" > /dev/null <<'YML'
services:
  web:
    image: nginx:1.27
    ports: ["80:80"]
YML
echo "Detour sample server" | sudo tee "$home/app/README.md" > /dev/null
sudo dd if=/dev/urandom of="$home/backups/db-2026-11-16.sql.gz" bs=1m count=3 2> /dev/null
sudo dd if=/dev/urandom of="$home/app/releases/v2.14.0.tar.gz" bs=1m count=5 2> /dev/null
sudo chown -R "$user:staff" "$home"
sudo chmod 700 "$home/.ssh"
sudo chmod 600 "$home/.ssh/authorized_keys"
for _ in $(seq 1 20); do
  ssh -o BatchMode=yes -o StrictHostKeyChecking=no -i "$key" "$user@127.0.0.1" true && break
  sleep 1
done

# The newest 6.9" iPhone, 13" iPad and iPhone Duo there are.
newest() {
  xcrun simctl list devices available -j | python3 -c '
import json, sys
d = json.load(sys.stdin)["devices"]
found = [x for k, v in sorted(d.items()) if "iOS" in k for x in v if sys.argv[1] in x["name"]]
print(found[-1]["udid"] if found else "")' "$1"
}
devices=${DETOUR_SHOT_DEVICES:-iphone ipad duo}
wanted() { case " $devices " in *" $1 "*) ;; *) return 1 ;; esac; }
phone=$(wanted iphone && newest "Pro Max" || true)
pad=$(wanted ipad && newest "iPad Pro 13-inch" || true)
duo=$(wanted duo && newest "iPhone Duo" || true)
[ -n "$phone$pad$duo" ] || { echo "no simulator of: $devices" >&2; exit 1; }
# As on a phone: no Mac keyboard attached.
defaults write com.apple.iphonesimulator ConnectHardwareKeyboard -bool false

boot() {
  xcrun simctl boot "$1" 2>/dev/null || true
  xcrun simctl bootstatus "$1" -b
  xcrun simctl ui "$1" appearance "${DETOUR_SHOT_APPEARANCE:-dark}"
  # No keyboard tips over the shots.
  xcrun simctl spawn "$1" defaults write com.apple.Preferences DidShowContinuousPathIntroduction -bool true
  xcrun simctl spawn "$1" defaults write com.apple.keyboard.preferences DidShowContinuousPathIntroduction -bool true
  xcrun simctl status_bar "$1" override --time 9:41 --dataNetwork wifi --wifiMode active --wifiBars 3 --cellularMode active --cellularBars 4 --batteryState charged --batteryLevel 100
}

# The debug app, built for the simulator: the same one runs on each of them.
xcodebuild -project Detour.xcodeproj -scheme Detour -configuration Debug -destination 'generic/platform=iOS Simulator' ARCHS=arm64 \
  -skipPackagePluginValidation -skipMacroValidation build | xcbeautify --renderer github-actions
app=$(find ~/Library/Developer/Xcode/DerivedData -maxdepth 6 -path '*/Build/Products/Debug-iphonesimulator/Detour.app' -newer "$key" 2>/dev/null | head -1)
echo "app: $app"

export SIMCTL_CHILD_DETOUR_SHOTS_KEY="$(cat "$key")"
export SIMCTL_CHILD_DETOUR_SHOTS_USER="$user"
# Every screen, in the app's order (android/scripts/screenshots.sh has the same names).
all="setup lock hosts host-new host-edit host-cert host-route group-settings terminal keyskb editor files sessions
  keys key key-soon key-future key-expired key-addcert key-import key-new snippets snippet-new
  proxies proxy-add teams team team-hosts team-history team-record team-restore team-rollback
  sync sync-setup sync-connect settings settings-theme settings-keyboard login-code login-wait groups"
# The App Store's screens in English, unless the run asks for others (to look at the UI). Those
# look over the keys' certificates too: made today, valid, expiring soon, not yet valid, expired.
screens=${DETOUR_SHOT_SCREENS:-hosts terminal files snippets keys}
[ "$screens" = all ] && screens=$all
if [ -n "${DETOUR_SHOT_SCREENS:-}" ]; then
  bash ../scripts/shot-certs.sh "$PWD/build/shot_certs"
  export SIMCTL_CHILD_DETOUR_SHOTS_CERTS="$(cat "$PWD/build/shot_certs")"
fi
lang=${DETOUR_SHOT_LANG:-en}
# What a device shows now. Of the Duo's displays (1 the outer, 3 the inner one) the one that is off
# comes out black: a file with nothing in it, which is dropped.
picture() {
  [ "$2" = duo ] || { xcrun simctl io "$1" screenshot "$out/$2-$3.png"; return; }
  local d name file
  for d in 1 3; do
    name=$([ $d = 1 ] && echo outer || echo inner)
    file="$out/duo-$name-$3.png"
    xcrun simctl io "$1" screenshot --display=$d "$file" || continue
    # The inner one, all black, is 106 KB; the emptiest screen of the app is over 250.
    [ "$(stat -f %z "$file")" -gt 150000 ] || rm "$file"
  done
}
shoot() {
  local dev=$1 kind=$2 n=1
  team_made=
  xcrun simctl install "$dev" "$app"
  # A launch before the shots: the vault is made, and the banners a new simulator shows once
  # (Apple Intelligence on the iPad) come and go before the first shot.
  xcrun simctl launch "$dev" dev.detour.ios -shot hosts -AppleLanguages "($lang)" -AppleLocale "${lang/-/_}"
  sleep 40
  for screen in $screens; do
    xcrun simctl terminate "$dev" dev.detour.ios 2>/dev/null || true
    xcrun simctl launch "$dev" dev.detour.ios -shot "$screen" -AppleLanguages "($lang)" -AppleLocale "${lang/-/_}"
    # The first launch makes the vault (and its key) first.
    case $screen in
      history*|login*|terminal|keyskb|editor|files|sessions) sleep 15 ;;
      # The team is made on the first of its screens.
      team*) sleep $([ -n "${team_made:-}" ] && echo 11 || echo 25); team_made=1 ;;
      *) sleep $([ $n = 1 ] && echo 15 || echo 10) ;;
    esac
    picture "$dev" "$kind" "$n-$screen"
    # What the debug screens wrote down (the terminal's text).
    data=$(xcrun simctl get_app_container "$dev" dev.detour.ios data 2>/dev/null || true)
    [ -f "$data/Documents/$screen.txt" ] && mv "$data/Documents/$screen.txt" "$out/$kind-$n-$screen.txt"
    n=$((n + 1))
  done
}
# One at a time: a runner hasn't the memory for more.
for d in "$phone iphone" "$pad ipad" "$duo duo"; do
  read -r id kind <<< "$d"
  [ -n "$kind" ] || continue
  boot "$id"
  shoot "$id" "$kind"
  xcrun simctl shutdown "$id" || true
done
ls -la "$out"
