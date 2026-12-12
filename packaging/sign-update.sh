#!/bin/sh
# Writes gridlock-update.json and gridlock-update.json.sig for the release
# files in the current folder. GridLock's updater installs a release only
# when this signature checks out against the public key built into it
# (packaging/update-public-key.txt).
#
#   GRIDLOCK_UPDATE_KEY='<Ed25519 private key, PEM>' sh sign-update.sh 1.3.0
#
# Needs openssl 3, sha256sum, stat and jq. The key is written to a private
# temp file for openssl and removed again; it is never printed.
set -eu
version=${1:?usage: sign-update.sh <version>}
: "${GRIDLOCK_UPDATE_KEY:?set GRIDLOCK_UPDATE_KEY to the release signing key}"
here=$(cd "$(dirname "$0")" && pwd)
win=GridLock-Setup-x86_64.exe
lin=gridlock-linux-x86_64.tar.gz
for f in "$win" "$lin"; do
  [ -f "$f" ] || { echo "sign-update: missing $f" >&2; exit 1; }
done
sha() { sha256sum "$1" | cut -d' ' -f1; }
jq -cn --arg v "$version" \
  --arg wn "$win" --arg ws "$(sha "$win")" --argjson wz "$(stat -c %s "$win")" \
  --arg ln "$lin" --arg ls "$(sha "$lin")" --argjson lz "$(stat -c %s "$lin")" \
  '{product: "gridlock", version: $v, files: {
      "windows-x86_64": {name: $wn, sha256: $ws, size: $wz},
      "linux-x86_64": {name: $ln, sha256: $ls, size: $lz}}}' > gridlock-update.json

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
(umask 077 && printf '%s\n' "$GRIDLOCK_UPDATE_KEY" > "$tmp/key.pem")
# The key must be the one whose public half GridLock carries.
pub=$(openssl pkey -in "$tmp/key.pem" -pubout -outform DER | tail -c 32 | od -An -tx1 | tr -d ' \n')
if [ "$pub" != "$(tr -d ' \n' < "$here/update-public-key.txt")" ]; then
  echo "sign-update: the key does not match packaging/update-public-key.txt" >&2
  exit 1
fi
openssl pkeyutl -sign -inkey "$tmp/key.pem" -rawin -in gridlock-update.json -out "$tmp/sig.bin"
openssl pkey -in "$tmp/key.pem" -pubout -out "$tmp/pub.pem"
openssl pkeyutl -verify -pubin -inkey "$tmp/pub.pem" -rawin -in gridlock-update.json -sigfile "$tmp/sig.bin" > /dev/null
od -An -tx1 -v "$tmp/sig.bin" | tr -d ' \n' > gridlock-update.json.sig
echo "signed gridlock-update.json for $version"
