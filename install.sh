#!/bin/sh
# GridLock installer for Linux (x86_64).
#
#   curl -fsSL https://raw.githubusercontent.com/HighImArtist/GridLock/main/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/HighImArtist/GridLock/main/install.sh | sh -s -- --uninstall
#
# Where the files come from, in this order:
#   1. next to this script (an unpacked release: ./install.sh)
#   2. a source build in this checkout:
#        cargo build --release -p gridlock-app -p gridlock-helper && ./install.sh
#   3. otherwise the latest GitHub release (GRIDLOCK_VERSION=v1.0.0 pins one),
#      checked against that release's SHA256SUMS before anything is installed.
#
# Installs (sudo asks for your password once):
#   /usr/bin/gridlock                                   the app, runs as you
#   /usr/libexec/gridlock/gridlock-helper               root:root 0755, run only through pkexec
#   /usr/share/polkit-1/actions/io.github.highimartist.gridlock.policy
#   /usr/share/applications/gridlock.desktop
#   /usr/share/doc/gridlock/                            license and third-party notices
# Uninstall keeps /var/lib/gridlock (restore points) and /etc/gridlock/vpn
# (tunnels): restore everything from the app first.
set -eu

REPO=HighImArtist/GridLock
ASSET=gridlock-linux-x86_64.tar.gz
POLICY=io.github.highimartist.gridlock.policy

say() { printf '%s\n' "$*"; }
die() { printf 'gridlock install: %s\n' "$*" >&2; exit 1; }

case "${1:-}" in
  "" | --uninstall) ;;
  -h | --help)
    say "usage: install.sh [--uninstall]    (GRIDLOCK_VERSION=v1.0.0 pins a release)"
    exit 0 ;;
  *) die "unknown option '$1' (only --uninstall)" ;;
esac

[ "$(uname -s)" = Linux ] || die "this installer is for Linux; on Windows use install.ps1"

if [ "$(id -u)" -eq 0 ]; then
  SUDO=
else
  command -v sudo >/dev/null 2>&1 || die "needs root: run it as root, or install sudo"
  SUDO=sudo
fi

if [ "${1:-}" = --uninstall ]; then
  $SUDO rm -f /usr/bin/gridlock /usr/libexec/gridlock/gridlock-helper \
    "/usr/share/polkit-1/actions/$POLICY" /usr/share/applications/gridlock.desktop
  $SUDO rm -rf /usr/share/doc/gridlock
  $SUDO rmdir /usr/libexec/gridlock 2>/dev/null || true
  say "GridLock removed. Restore points in /var/lib/gridlock and tunnels in /etc/gridlock/vpn were kept."
  exit 0
fi

[ "$(uname -m)" = x86_64 ] || die "only x86_64 builds are published (this is $(uname -m)); build from source instead"

# 1 and 2: only when run as a file (piped into sh, $0 is the shell).
bin= pkg= doc=
case "$0" in
  install.sh | */install.sh)
    here=$(cd "$(dirname "$0")" && pwd)
    if [ -x "$here/gridlock" ] && [ -x "$here/gridlock-helper" ] && [ -f "$here/$POLICY" ]; then
      bin=$here pkg=$here doc=$here
    else
      target=${CARGO_TARGET_DIR:-$here/target}
      case "$target" in /*) ;; *) target=$here/$target ;; esac
      if [ -x "$target/release/gridlock" ] && [ -x "$target/release/gridlock-helper" ] \
        && [ -f "$here/packaging/linux/$POLICY" ]; then
        bin=$target/release pkg=$here/packaging/linux doc=$here
        say "Installing the source build from $bin"
      fi
    fi ;;
esac

# 3: download and verify.
if [ -z "$bin" ]; then
  if command -v curl >/dev/null 2>&1; then
    fetch() { curl -fsSL --proto '=https' --tlsv1.2 -o "$2" "$1"; }
  elif command -v wget >/dev/null 2>&1; then
    fetch() { wget -q --https-only -O "$2" "$1"; }
  else
    die "needs curl or wget"
  fi
  command -v sha256sum >/dev/null 2>&1 || die "needs sha256sum (coreutils)"
  if [ -n "${GRIDLOCK_VERSION:-}" ]; then
    base=https://github.com/$REPO/releases/download/$GRIDLOCK_VERSION
  else
    base=https://github.com/$REPO/releases/latest/download
  fi
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  trap 'rm -rf "$tmp"; exit 1' INT TERM
  say "Downloading GridLock (${GRIDLOCK_VERSION:-latest release})..."
  fetch "$base/$ASSET" "$tmp/$ASSET" || die "download failed: $base/$ASSET"
  fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS" || die "download failed: $base/SHA256SUMS"
  (cd "$tmp" && grep " \*\{0,1\}$ASSET\$" SHA256SUMS | sha256sum -c --status -) \
    || die "checksum check failed for $ASSET: nothing was installed"
  tar -xzf "$tmp/$ASSET" -C "$tmp"
  bin=$tmp/gridlock-linux-x86_64 pkg=$bin doc=$bin
fi

for f in "$bin/gridlock" "$bin/gridlock-helper" "$pkg/$POLICY" "$pkg/gridlock.desktop"; do
  [ -f "$f" ] || die "missing $f"
done

[ -n "$SUDO" ] && say "Installing into /usr (sudo asks for your password)..."
$SUDO install -o root -g root -m 0755 "$bin/gridlock" /usr/bin/gridlock
$SUDO install -o root -g root -m 0755 -d /usr/libexec/gridlock
$SUDO install -o root -g root -m 0755 "$bin/gridlock-helper" /usr/libexec/gridlock/gridlock-helper
$SUDO install -D -o root -g root -m 0644 "$pkg/$POLICY" "/usr/share/polkit-1/actions/$POLICY"
$SUDO install -D -o root -g root -m 0644 "$pkg/gridlock.desktop" /usr/share/applications/gridlock.desktop
for f in LICENSE THIRD-PARTY-NOTICES.txt; do
  if [ -f "$doc/$f" ]; then
    $SUDO install -D -o root -g root -m 0644 "$doc/$f" "/usr/share/doc/gridlock/$f"
  fi
done

command -v pkexec >/dev/null 2>&1 \
  || say "Note: pkexec (polkit) is missing. GridLock runs, but changes that need root stay off until polkit is installed."
say "GridLock installed. Start it from the app menu, or run: gridlock"
