#!/bin/bash
# Keys with OpenSSH user certificates for the phone apps' screenshots (ios/scripts/screenshots.sh,
# android/scripts/screenshots.sh): a CA and four keys signed by it, one for each state a
# certificate is shown in, valid relative to today. Writes them to $1 as blocks separated by a
# line `---`: the key's name, its certificate line, then its private key.
set -euo pipefail
out=$1
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
ssh-keygen -q -t ed25519 -N '' -C ops-ca -f "$dir/ca"

# name | users | key ID | validity
certs='ci-deploy|deploy,root|ci-deploy@platform|-30d:+180d
oncall|oncall,deploy|oncall-maria|-25d:+3d
release|release|release-2027|+6d:+96d
contractor|deploy|contractor-dk|-120d:-9d'

: > "$out"
first=1
while IFS='|' read -r name users id validity; do
  ssh-keygen -q -t ed25519 -N '' -C "$name" -f "$dir/$name"
  ssh-keygen -q -s "$dir/ca" -I "$id" -n "$users" -V "$validity" "$dir/$name.pub" 2> /dev/null
  [ $first = 1 ] || echo --- >> "$out"
  first=0
  { echo "$name"; tr -d '\r' < "$dir/$name-cert.pub"; tr -d '\r' < "$dir/$name"; } >> "$out"
done <<< "$certs"
