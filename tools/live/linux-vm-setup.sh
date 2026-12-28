#!/usr/bin/env bash
# Runs INSIDE the throwaway VM: installs GridLock from the folder given as
# $1 (an unpacked release) and everything the live tests need to have
# something real to act on.
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
src="${1:?folder with the unpacked GridLock release}"

sudo apt-get update -qq
# What a desktop PC has and the cloud image lacks: sound, printing, a virus
# scanner, Flatpak, KDE's settings reader, WireGuard and the polkit prompt.
sudo apt-get install -y -q --no-install-recommends \
    pipewire pipewire-pulse wireplumber cups clamav clamav-daemon flatpak \
    wireguard-tools iproute2 nftables polkitd pkexec libkf6config-bin dbus-user-session iputils-ping

# GridLock itself, with its own installer.
"$src/install.sh"

# The consent prompt: this VM answers yes for GridLock's own polkit actions,
# so the tests go through pkexec and the installed helper like the program.
sudo tee /etc/polkit-1/rules.d/49-gridlock-live-test.rules >/dev/null <<'RULE'
polkit.addRule(function (action, subject) {
    if (action.id.indexOf("io.github.highimartist.gridlock") === 0 && subject.user === "player") {
        return polkit.Result.YES;
    }
});
RULE

sudo modprobe tcp_bbr || true
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
sudo loginctl enable-linger player
systemctl --user enable --now pipewire pipewire-pulse wireplumber 2>/dev/null || true
# Virus definitions, so the scan has something to match against.
sudo systemctl stop clamav-freshclam 2>/dev/null || true
sudo freshclam --quiet || true
echo "setup done"
