#!/usr/bin/env bash
# Live, reversible root checks on the real Linux system through GridLock's own
# privileged path: `gridlock-helper apply-tweak|apply-lever|apply-bundle`, then
# `rollback-tweak|rollback-bundle`, each value read independently from /proc
# or /sys before, after apply and after rollback. A value that isn't back is
# restored by hand at once and the test is marked FAILED.
#
# Usage: tools/live-linux-root.sh <path/to/gridlock-helper> [test ...]
#   Tests (default: all): swappiness split-lock max-map-count dmesg-restrict
#   protected-files kptr-restrict ptrace io-scheduler cpu-tune bundle-gaming
#   refusals
#   Root: `sudo -n`, or GRIDLOCK_SUDO_PASS_FILE=<file> (read by sudo -S, never
#   printed). Never uses pkexec. Rows go to stdout as Markdown table lines.
#   Exit 3: the guard found the PC busy before a test; nothing was applied
#   for that test, rerun the remaining tests later.
#
# Only runtime-only settings that a reboot resets are listed here; see
# TESTLOG.md for the rules.
set -u

HELPER=${1:?usage: live-linux-root.sh <gridlock-helper> [test ...]}
shift
[ -x "$HELPER" ] || { echo "not executable: $HELPER" >&2; exit 2; }
PASSFILE=${GRIDLOCK_SUDO_PASS_FILE:-}
STORE=/var/lib/gridlock/snapshots.json
BUSY_RE=${GRIDLOCK_BUSY_RE:-'wineserver|wine64|proton|gamescope'}

asroot() {
    if [ -n "$PASSFILE" ]; then sudo -k -S -p '' "$@" <"$PASSFILE"; else sudo -n "$@"; fi
}

guard() {
    local busy gpu
    busy=$(pgrep -af "$BUSY_RE" | grep -v -e "^$$ " -e "live-linux-root" || true)
    # Median of three samples a second apart: the desktop alone idles near
    # 18-20 %, a benchmark keeps it far above.
    gpu=$(for _ in 1 2 3; do
        nvidia-smi --query-gpu=utilization.gpu --format=csv,noheader,nounits 2>/dev/null | sort -n | tail -1
        sleep 1
    done | sort -n | sed -n 2p)
    if [ -n "$busy" ] || [ "${gpu:-0}" -ge 20 ]; then
        echo "BUSY before $1 (gpu ${gpu:-?} %): ${busy:-gpu}" >&2
        exit 3
    fi
}

# Current value(s) of the given /proc or /sys files, "a / b" joined.
readvals() {
    local out="" f v
    for f in "$@"; do
        v=$(tr -s ' \n' ' ' <"$f" 2>/dev/null | sed 's/ $//') || v="?"
        out="${out:+$out / }$v"
    done
    printf '%s' "$out"
}

# Restore one file to an earlier reading (bracketed scheduler lists too).
restore_by_hand() {
    local f=$1 v=$2
    case $v in *\[*) v=${v#*[}; v=${v%%]*} ;; esac
    asroot sh -c 'printf %s "$1" > "$2"' _ "$v" "$f"
}

store_count() {
    [ -r "$STORE" ] && grep -o '"tweak_id"' "$STORE" | wc -l || echo 0
}

helper() {
    # One JSON line on stdout; the helper's own log line goes to stderr.
    asroot "$HELPER" "$@" 2>/dev/null
}

short() { sed -E 's/.*"message":"([^"]*)".*/\1/' | cut -c1-120; }
ok() { printf '%s' "$1" | grep -q '"ok":true'; }

# round_trip <label> <apply args (one string)> <rollback args> <files...>
round_trip() {
    local label=$1 apply=$2 rollback=$3
    shift 3
    guard "$label"
    local before applied restored ra rr ra_json rr_json result="ok" i f
    local -a orig=()
    for f in "$@"; do orig+=("$(readvals "$f")"); done
    before=$(readvals "$@")
    # shellcheck disable=SC2086
    ra_json=$(helper $apply)
    ra=$(printf '%s' "$ra_json" | short)
    applied=$(readvals "$@")
    # shellcheck disable=SC2086
    rr_json=$(helper $rollback)
    rr=$(printf '%s' "$rr_json" | short)
    restored=$(readvals "$@")
    if [ "$restored" != "$before" ]; then
        result="FAILED: rollback left '$restored'; restored by hand"
        i=0
        for f in "$@"; do
            [ "$(readvals "$f")" = "${orig[$i]}" ] || restore_by_hand "$f" "${orig[$i]}"
            i=$((i + 1))
        done
        restored="$(readvals "$@") (by hand)"
    elif ! ok "$ra_json"; then
        result="FAILED: apply answered: $ra"
    elif ! ok "$rr_json"; then
        result="FAILED: rollback answered: $rr (values are back)"
    elif [ "$applied" = "$before" ]; then
        result="no change: $ra"
    else
        result="ok: $ra; $rr"
    fi
    printf '| %s | %s | %s | %s | %s | %s |\n' "$(date '+%F %H:%M')" "$label" "$before" "$applied" "$restored" "$result (store entries left: $(store_count))"
}

refusal() {
    local label=$1 expect=$2 out
    shift 2
    guard "$label"
    out=$(helper "$@")
    if printf '%s' "$out" | grep -q '"ok":false' && printf '%s' "$out" | grep -qi -- "$expect"; then
        printf '| %s | %s | — | refused | — | ok: %s |\n' "$(date '+%F %H:%M')" "$label" "$(printf '%s' "$out" | short)"
    else
        printf '| %s | %s | — | ? | — | FAILED: %s |\n' "$(date '+%F %H:%M')" "$label" "$(printf '%s' "$out" | cut -c1-160)"
    fi
}

S=/proc/sys
CPU=/sys/devices/system/cpu
GOVS=$(ls -d $CPU/cpufreq/policy*/scaling_governor 2>/dev/null)

run() {
    case $1 in
        swappiness) round_trip linux.vm.swappiness "apply-tweak linux.vm.swappiness" "rollback-tweak linux.vm.swappiness" $S/vm/swappiness ;;
        split-lock) round_trip linux.kernel.split-lock-off "apply-tweak linux.kernel.split-lock-off" "rollback-tweak linux.kernel.split-lock-off" $S/kernel/split_lock_mitigate ;;
        max-map-count) round_trip linux.vm.max-map-count "apply-tweak linux.vm.max-map-count" "rollback-tweak linux.vm.max-map-count" $S/vm/max_map_count ;;
        dmesg-restrict) round_trip linux.sec.dmesg-restrict "apply-tweak linux.sec.dmesg-restrict" "rollback-tweak linux.sec.dmesg-restrict" $S/kernel/dmesg_restrict ;;
        protected-files) round_trip linux.sec.protected-files "apply-tweak linux.sec.protected-files" "rollback-tweak linux.sec.protected-files" $S/fs/protected_fifos $S/fs/protected_regular ;;
        kptr-restrict) round_trip linux.sec.kptr-restrict "apply-tweak linux.sec.kptr-restrict" "rollback-tweak linux.sec.kptr-restrict" $S/kernel/kptr_restrict ;;
        ptrace) round_trip linux.sec.ptrace-admin-only "apply-tweak linux.sec.ptrace-admin-only" "rollback-tweak linux.sec.ptrace-admin-only" $S/kernel/yama/ptrace_scope ;;
        io-scheduler)
            # Never let this run write the NVMe system disk: only when every
            # NVMe drive already has `none` (then the tweak plans no write there).
            local d
            for d in /sys/block/nvme*; do
                grep -q '\[none\]' "$d/queue/scheduler" || { echo "| $(date '+%F %H:%M') | linux.io.scheduler | — | — | — | skipped: $(basename "$d") is not on none |"; return; }
            done
            round_trip linux.io.scheduler "apply-tweak linux.io.scheduler" "rollback-tweak linux.io.scheduler" /sys/block/nvme*/queue/scheduler /sys/block/sd*/queue/scheduler
            ;;
        cpu-tune) round_trip "linux.cpu.tune 1:90" "apply-lever linux.cpu.tune 1:90" "rollback-tweak linux.cpu.tune" $CPU/intel_pstate/no_turbo $CPU/intel_pstate/max_perf_pct ;;
        bundle-gaming) round_trip "linux.bundle.gaming (admin part)" "apply-bundle linux.bundle.gaming" "rollback-bundle linux.bundle.gaming" $S/kernel/split_lock_mitigate $S/vm/swappiness $S/vm/max_map_count ;;
        refusals)
            refusal "helper refuses a user-level tweak" "admin rights" apply-tweak linux.power.profile-performance
            refusal "helper refuses a path as id" "refused" apply-tweak ../../etc/shadow
            # shellcheck disable=SC2086
            local g0; g0=$(readvals $GOVS)
            refusal "helper: governor refused next to power-profiles-daemon" "power-profiles" apply-tweak linux.cpu.governor-performance
            # shellcheck disable=SC2086
            [ "$(readvals $GOVS)" = "$g0" ] || { echo "governor changed despite refusal; rolling back" >&2; helper rollback-tweak linux.cpu.governor-performance >/dev/null; }
            refusal "helper: EPP refused next to power-profiles-daemon" "power-profiles" apply-tweak linux.cpu.epp-performance
            ;;
        *) echo "unknown test $1" >&2; return 1 ;;
    esac
}

asroot true || { echo "no root: set GRIDLOCK_SUDO_PASS_FILE or run sudo -v first" >&2; exit 2; }
store_existed=no
[ -e /var/lib/gridlock ] && store_existed=yes
echo "store /var/lib/gridlock existed before: $store_existed" >&2

if [ $# -eq 0 ]; then
    set -- swappiness split-lock max-map-count dmesg-restrict protected-files kptr-restrict ptrace io-scheduler cpu-tune bundle-gaming refusals
fi
for t in "$@"; do run "$t"; done

echo "store entries left: $(store_count)" >&2
