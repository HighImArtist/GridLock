#!/usr/bin/env bash
# Functional checks in the throwaway VM (tools/live/linux-vm.sh up):
#   1. bundles, undo, a WireGuard tunnel and the kill switch (inside the VM,
#      see linux-vm-inside.sh);
#   2. the inbound firewall really refusing a new connection from outside,
#      while connections that already exist keep working.
# Needs GridLock installed in the VM and its polkit test rule.
set -u
here=$(cd "$(dirname "$0")" && pwd)
vm="$here/linux-vm.sh"
H="pkexec /usr/libexec/gridlock/gridlock-helper"
fail=0

"$vm" push "$here/linux-vm-inside.sh"
# Detached: the kill switch cuts this SSH session for a moment.
"$vm" ssh "chmod +x linux-vm-inside.sh; rm -f functional.log functional.done; nohup sh -c './linux-vm-inside.sh > functional.log 2>&1; touch functional.done' >/dev/null 2>&1 &"
for _ in $(seq 1 40); do
    sleep 5
    if timeout 12 "$vm" ssh "test -e functional.done" 2>/dev/null; then break; fi
done
"$vm" ssh "cat functional.log" || fail=1
"$vm" ssh "grep -q '^TOTAL pass [0-9]*, fail 0$' functional.log" || fail=1

echo "== inbound firewall, from outside the VM"
note() { if [ "$2" = "$3" ]; then echo "PASS $1"; else echo "FAIL $1"; fail=1; fi; }
timeout 12 "$vm" ssh true; note "firewall off: a new connection from outside gets in" $? 0
# On for 30 seconds, then off again by itself; this session returns at once.
"$vm" ssh "nohup sh -c '$H apply-tweak linux.fw.inbound-deny > fw.log 2>&1; (curl -sS -o /dev/null --max-time 6 http://archive.ubuntu.com/ubuntu/dists/resolute/InRelease && echo outbound-ok || echo outbound-cut) >> fw.log 2>&1; sleep 30; $H rollback-tweak linux.fw.inbound-deny >> fw.log 2>&1' >/dev/null 2>&1 &"
sleep 8
timeout 12 "$vm" ssh true 2>/dev/null; rc=$?
note "firewall on: a new connection from outside is refused" "$([ $rc -ne 0 ] && echo refused || echo got-in)" refused
for _ in $(seq 1 12); do
    sleep 5
    if timeout 12 "$vm" ssh true 2>/dev/null; then break; fi
done
timeout 12 "$vm" ssh true; note "firewall off again: a new connection gets in" $? 0
"$vm" ssh "grep -o '\"message\":\"[^\"]*\"' fw.log; grep outbound fw.log"
"$vm" ssh "grep -q outbound-ok fw.log"; note "firewall on: this PC's own connections to the internet kept working" $? 0
"$vm" ssh "sudo -n nft list table inet gridlock_inbound" >/dev/null 2>&1; note "firewall off again: its rules are gone" "$([ $? -ne 0 ] && echo gone || echo left)" gone

[ $fail -eq 0 ] && echo "FUNCTIONAL: all passed" || echo "FUNCTIONAL: FAILURES"
exit $fail
