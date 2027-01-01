#!/bin/bash
# Screenshots of the Android app, to look over its whole UI in any language, light or dark: the
# debug app fills a vault of its own with sample hosts, keys with certificates (made today, see
# scripts/shot-certs.sh) and a team with history, and opens one screen per launch (the `shot`
# extra, see app/src/main/java/dev/detour/android/Shots.kt). The terminal and the files are real,
# over SSH to a Docker container on this computer (without Docker they show the connection failing).
#
#   android/scripts/build-core.sh release x86_64 && (cd android && ./gradlew assembleDebug)
#   emulator -avd <avd> -no-snapshot &
#   ANDROID_SERIAL=emulator-5554 android/scripts/screenshots.sh
#   DETOUR_SHOT_SCREENS=all DETOUR_SHOT_LANG=ru DETOUR_SHOT_APPEARANCE=light android/scripts/screenshots.sh emulator-5554
#
# DETOUR_SHOT_SCREENS: screen names (the list `all` below), `all`, or unset for the store's five.
# DETOUR_SHOT_LANG: en (default), ru, uk, de, es, pt-BR, zh-Hans. DETOUR_SHOT_APPEARANCE: dark
# (default) or light. The app's data on the emulator is cleared first.
# Out: android/build/screenshots/<n>-<screen>.png
set -euo pipefail
cd "$(dirname "$0")/.."
repo=$(cd .. && pwd)
out="$PWD/build/screenshots"
rm -rf "$out"
mkdir -p "$out"

sdk="${ANDROID_HOME:-${LOCALAPPDATA:-$HOME/Library}/Android/Sdk}"
adb=$(command -v adb || echo "$sdk/platform-tools/adb")
serial=${1:-${ANDROID_SERIAL:-}}
if [ -z "$serial" ]; then
  serial=$("$adb" devices | awk 'NR > 1 && $2 == "device" { print $1 }')
  [ "$(echo "$serial" | wc -w)" = 1 ] || { echo "more than one device: give its serial (ANDROID_SERIAL or the first argument)" >&2; exit 1; }
fi
# adb, tried again if its server went away meanwhile (another tool may restart it).
a() {
  local i
  for i in 1 2 3; do
    "$adb" -s "$serial" "$@" && return 0
    sleep 3
    "$adb" start-server > /dev/null 2>&1 || true
    "$adb" -s "$serial" wait-for-device
  done
  return 1
}
pkg=dev.detour.android

all="setup lock hosts host-new host-edit host-cert host-route group-settings terminal keyskb editor files sessions tunnel-new
keys key key-soon key-future key-expired key-addcert key-import key-new snippets snippet-new proxies proxy-add
teams team team-hosts team-history team-record team-rollback sync sync-setup sync-connect settings
settings-theme settings-keyboard groups"
screens=${DETOUR_SHOT_SCREENS:-hosts terminal files snippets keys}
[ "$screens" = all ] && screens=$all
lang=${DETOUR_SHOT_LANG:-en}
appearance=${DETOUR_SHOT_APPEARANCE:-dark}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Keys with certificates, valid relative to today.
bash "$repo/scripts/shot-certs.sh" "$work/certs"

# An SSH server for the terminal and the files: a user of its own with a tidy home and a short
# prompt, and a key only the app gets. The emulator reaches this computer at 10.0.2.2.
port=${DETOUR_SHOT_SSH_PORT:-2290}
ssh-keygen -q -t ed25519 -N '' -C detour-screenshots -f "$work/key"
# Docker Desktop stops its engine when idle: started again if it is there.
docker info > /dev/null 2>&1 || timeout 240 docker desktop start > /dev/null 2>&1 || true
if docker info > /dev/null 2>&1; then
  docker rm -f detour-shots-ssh > /dev/null 2>&1 || true
  docker run -d --name detour-shots-ssh --hostname build-server -p "$port:22" -e "KEY=$(cat "$work/key.pub")" alpine:3.22 sh -c '
    apk add --no-cache openssh bash > /dev/null && ssh-keygen -A > /dev/null
    adduser -D -s /bin/bash deploy && sed -i "s/^deploy:!/deploy:*/" /etc/shadow
    h=/home/deploy
    mkdir -p $h/.ssh $h/app/releases $h/logs $h/backups
    echo "$KEY" > $h/.ssh/authorized_keys
    echo "PS1=\"\\u@\\h:\\w\\$ \"" > $h/.bashrc
    echo ". ~/.bashrc" > $h/.bash_profile
    printf "%s\n" "09:40:02 INFO  deploy started v2.14.0" "09:40:05 INFO  GET /health 200 4ms" "09:40:07 WARN  slow query 412ms" \
      "09:40:09 INFO  POST /api/login 200 38ms" "09:40:11 ERROR GET /api/report 500 1.2s" "09:40:12 INFO  db 10.0.2.5:5432 ok" \
      "09:40:14 INFO  deploy finished" > $h/logs/app.log
    printf "services:\n  web:\n    image: nginx:1.27\n    ports: [\"80:80\"]\n" > $h/app/docker-compose.yml
    echo "Detour sample server" > $h/app/README.md
    head -c 3145728 /dev/urandom > $h/backups/db-2026-11-16.sql.gz
    head -c 5242880 /dev/urandom > $h/app/releases/v2.14.0.tar.gz
    chown -R deploy:deploy $h && chmod 700 $h/.ssh && : > /etc/motd
    exec /usr/sbin/sshd -D -e' > /dev/null
  for _ in $(seq 1 60); do docker logs detour-shots-ssh 2>&1 | grep -q "Server listening" && break; sleep 1; done
else
  echo "no Docker: the terminal and the files will show the connection failing" >&2
fi

# A clean app, as a phone shows it: the language, light or dark, a tidy status bar.
apk=app/build/outputs/apk/debug/app-debug.apk
a install -r "$apk" > /dev/null
a shell pm clear "$pkg" > /dev/null
a shell pm grant "$pkg" android.permission.POST_NOTIFICATIONS 2> /dev/null || true
a shell cmd locale set-app-locales "$pkg" --locales "$lang"
a shell cmd uimode night "$([ "$appearance" = light ] && echo no || echo yes)" > /dev/null
a shell settings put global sysui_demo_allowed 1
demo() { a shell am broadcast -a com.android.systemui.demo -e command "$@" > /dev/null; }
demo enter
demo clock -e hhmm 0941
demo battery -e level 100 -e plugged false
demo network -e wifi show -e level 4 -e mobile show -e datatype none -e level 4
demo notifications -e visible false

certs=$(base64 -w0 < "$work/certs")
key=$(base64 -w0 < "$work/key")
launch() {
  a shell am force-stop "$pkg"
  a logcat -c
  a shell am start -W -n "$pkg/.MainActivity" --es shot "$1" --es certs "$certs" --es key "$key" --es sshPort "$port" > /dev/null
}
# Until the app says the screen is up (the vault's screens have no such line: a few seconds).
settle() {
  case $1 in
    setup | lock) sleep 5; return ;;
  esac
  for _ in $(seq 1 60); do
    a logcat -d -s DetourShots:I > "$work/log"
    grep -q "ready $1" "$work/log" && break
    sleep 1
  done
  sleep 1
}

# The first launch makes the vault, its keys and the team.
launch hosts
settle hosts
n=1
for screen in $screens; do
  launch "$screen"
  settle "$screen"
  a exec-out screencap -p > "$out/$n-$screen.png"
  n=$((n + 1))
done
a shell am force-stop "$pkg"
demo exit
ls -la "$out"
