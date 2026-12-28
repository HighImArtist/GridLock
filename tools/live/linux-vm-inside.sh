#!/usr/bin/env bash
# Runs INSIDE the throwaway VM (tools/live/linux-vm-functional.sh copies and
# starts it). Checks that need more than "the value changed", through the
# installed helper and polkit, the way the app does it:
#   bundles, undo of one bundle, undo everything;
#   a WireGuard tunnel through GridLock, and the kill switch really cutting
#   everything that does not go through the tunnel.
# The kill switch can cut the SSH session that started this, so it runs
# detached, writes to ~/functional.log and always cleans up.
set -u
H="pkexec /usr/libexec/gridlock/gridlock-helper"
pass=0
fail=0
ok() { echo "PASS $1"; pass=$((pass + 1)); }
bad() { echo "FAIL $1"; fail=$((fail + 1)); }
works() { local n=$1; shift; if "$@" >/dev/null 2>&1; then ok "$n"; else bad "$n"; fi; }
blocked() { local n=$1; shift; if "$@" >/dev/null 2>&1; then bad "$n"; else ok "$n"; fi; }
is() { if [ "$(sysctl -n "$2")" = "$3" ]; then ok "$1: $2 = $3"; else bad "$1: $2 is $(sysctl -n "$2"), wanted $3"; fi; }
gl() { echo "  gridlock $*: $($H "$@" 2>&1 | grep -o '"message":"[^"]*"' | head -1)"; }
web() { curl -sS -o /dev/null --max-time 6 http://archive.ubuntu.com/ubuntu/dists/resolute/InRelease; }

cleanup() {
    $H killswitch-disarm >/dev/null 2>&1
    $H vpn-down gltest >/dev/null 2>&1
    $H vpn-forget gltest >/dev/null 2>&1
    $H rollback-all >/dev/null 2>&1
    sudo -n ip netns del glsrv 2>/dev/null
    sudo -n ip link del glv0 2>/dev/null
    sudo -n rm -f /etc/wireguard/gl-live-server.key
    rm -rf "$work"
}
work=$(mktemp -d)
trap cleanup EXIT

echo "== bundles and undo"
is "before" fs.protected_fifos 1
is "before" net.ipv4.conf.all.accept_redirects 1
is "before" kernel.split_lock_mitigate 1
gl apply-bundle linux.bundle.hardening
is "hardening bundle on" fs.protected_fifos 2
is "hardening bundle on" net.ipv4.conf.all.accept_redirects 0
is "hardening bundle on" net.ipv4.conf.all.send_redirects 0
gl rollback-bundle linux.bundle.hardening
is "hardening bundle undone" fs.protected_fifos 1
is "hardening bundle undone" net.ipv4.conf.all.accept_redirects 1
is "hardening bundle undone" net.ipv4.conf.all.send_redirects 1
gl apply-bundle linux.bundle.hardening
gl apply-tweak linux.kernel.split-lock-off
gl apply-tweak linux.fw.inbound-deny
is "three changes on" kernel.split_lock_mitigate 0
works "three changes on: firewall table is loaded" sudo -n nft list table inet gridlock_inbound
gl rollback-all
is "undo everything" fs.protected_fifos 1
is "undo everything" net.ipv4.conf.all.accept_redirects 1
is "undo everything" kernel.split_lock_mitigate 1
blocked "undo everything: firewall table is gone" sudo -n nft list table inet gridlock_inbound

echo "== VPN and kill switch"
# A second "machine" in a network namespace is the VPN server.
sudo -n ip netns add glsrv
sudo -n ip link add glv0 type veth peer name glv1
sudo -n ip link set glv1 netns glsrv
sudo -n ip addr add 10.99.0.2/24 dev glv0
sudo -n ip link set glv0 up
sudo -n ip netns exec glsrv ip addr add 10.99.0.1/24 dev glv1
sudo -n ip netns exec glsrv ip link set glv1 up
sudo -n ip netns exec glsrv ip link set lo up
(umask 077; wg genkey > "$work/s.key"; wg genkey > "$work/c.key")
wg pubkey < "$work/s.key" > "$work/s.pub"
wg pubkey < "$work/c.key" > "$work/c.pub"
sudo -n ip netns exec glsrv ip link add wgs type wireguard
# Ubuntu's AppArmor profile lets wg read keys only below /etc/wireguard.
sudo -n install -m 600 "$work/s.key" /etc/wireguard/gl-live-server.key
sudo -n ip netns exec glsrv wg set wgs listen-port 51820 private-key /etc/wireguard/gl-live-server.key peer "$(cat "$work/c.pub")" allowed-ips 10.88.0.2/32
sudo -n ip netns exec glsrv ip addr add 10.88.0.1/24 dev wgs
sudo -n ip netns exec glsrv ip link set wgs up
printf '[Interface]\nPrivateKey = %s\nAddress = 10.88.0.2/24\n\n[Peer]\nPublicKey = %s\nEndpoint = 10.99.0.1:51820\nAllowedIPs = 10.88.0.0/24\nPersistentKeepalive = 5\n' "$(cat "$work/c.key")" "$(cat "$work/s.pub")" > "$work/gltest.conf"

works "before: the web is reachable" web
blocked "before: the VPN server's inner address is not reachable" ping -c1 -W2 10.88.0.1
sum=$(sha256sum < "$work/gltest.conf" | cut -d' ' -f1)
echo "  gridlock vpn-import: $($H vpn-import gltest "$sum" < "$work/gltest.conf" 2>&1 | grep -o '"message":"[^"]*"' | head -1)"
works "imported: the config is stored" sudo -n test -s /etc/gridlock/vpn/gltest.conf
blocked "imported: a normal account can't read the private key" cat /etc/gridlock/vpn/gltest.conf
# A config that would run a command as root is refused.
printf '[Interface]\nPrivateKey = %s\nAddress = 10.88.0.3/24\nPostUp = touch /root/gl-owned\n\n[Peer]\nPublicKey = %s\nEndpoint = 10.99.0.1:51820\nAllowedIPs = 10.88.0.0/24\n' "$(cat "$work/c.key")" "$(cat "$work/s.pub")" > "$work/evil.conf"
esum=$(sha256sum < "$work/evil.conf" | cut -d' ' -f1)
echo "  gridlock vpn-import (with PostUp): $($H vpn-import glevil "$esum" < "$work/evil.conf" 2>&1 | grep -o '"message":"[^"]*"' | head -1)"
blocked "a config with a PostUp command is not stored" sudo -n test -e /etc/gridlock/vpn/glevil.conf
gl vpn-up gltest
works "tunnel up: the interface exists" ip link show gltest
works "tunnel up: wg-quick has its copy" sudo -n grep -q '^# GridLock' /etc/wireguard/gltest.conf
works "tunnel up: the server answers through the tunnel" ping -c2 -W2 10.88.0.1
hs=$(sudo -n wg show gltest latest-handshakes | awk '{print $2}')
if [ "${hs:-0}" -gt 0 ]; then ok "tunnel up: WireGuard handshake done"; else bad "tunnel up: no WireGuard handshake"; fi
works "tunnel up, kill switch off: the web is still reachable outside the tunnel" web
gl killswitch-arm gltest
echo "  gridlock killswitch-status: $($H killswitch-status 2>&1 | grep -o '"message":"[^"]*"' | head -1)"
works "kill switch on: traffic through the tunnel passes" ping -c2 -W2 10.88.0.1
blocked "kill switch on: the web outside the tunnel is cut" web
blocked "kill switch on: the gateway outside the tunnel is cut" ping -c1 -W2 10.0.2.2
blocked "kill switch on: DNS outside the tunnel is cut" timeout 6 resolvectl query --cache=no example.org
# The tunnel dropping must not open the leak: that is what a kill switch is for.
sudo -n ip link set gltest down
blocked "kill switch on, tunnel interface down: still nothing leaks" web
sudo -n ip link set gltest up
gl killswitch-disarm
works "kill switch off: the web is back" web
gl vpn-down gltest
blocked "tunnel down: the interface is gone" ip link show gltest
blocked "tunnel down: wg-quick's copy is removed" sudo -n test -e /etc/wireguard/gltest.conf
gl vpn-forget gltest
blocked "forgotten: the config is deleted" sudo -n test -e /etc/gridlock/vpn/gltest.conf
blocked "nothing was run from the refused config" sudo -n test -e /root/gl-owned

echo "TOTAL pass $pass, fail $fail"
