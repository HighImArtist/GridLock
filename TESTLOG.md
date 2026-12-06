# GridLock — live test log

Live tests on the development PC (Kubuntu 26.04, kernel 7.0, i5-12400F,
RTX 5060 Ti, driver 620.x, power-profiles-daemon and ufw active). Rules:

- Only runtime-only, instantly reversible settings that don't touch
  networking, firewall, VPN, boot, kernel cmdline, drivers, services,
  packages, display layout or GPU clocks/power. Everything else is tested
  in simulation / fake roots only.
- Every test: snapshot → apply → verify → rollback → verify the original
  value is back, in one run, through GridLock's own code path.
- Root tests run the helper binary directly under `sudo`
  (`tools/live-linux-root.sh`); no helper or polkit policy is installed
  system-wide, and no GUI password prompt is triggered.
- Before every test: no process matching
  a game, Wine/Proton or benchmark workload (pattern in `GRIDLOCK_BUSY_RE`),
  and GPU utilization under 20 % (median of three samples; the desktop
  alone idles at 18–20 %). Other workloads on the same PC must not be disturbed.

How to run:

```sh
# user level (power profile) and the read-only report
GRIDLOCK_LIVE=1 cargo test -p gridlock-platform --test live_linux -- --ignored --nocapture
# root level, through gridlock-helper under sudo
cargo build -p gridlock-helper
GRIDLOCK_SUDO_PASS_FILE=<file> tools/live-linux-root.sh "$CARGO_TARGET_DIR/debug/gridlock-helper"
```

## Results

| Date / time | Setting | Before | Applied | Restored | Result |
|---|---|---|---|---|---|
| 2026-12-04 13:51 | linux.power.profile-performance (user level, engine in-process) | balanced | performance | balanced | ok: applied, rolled back, original back; user store left empty (removed afterwards, it did not exist before) |
| 2026-12-04 15:36 | linux.vm.swappiness (helper, root) | 60 | 10 | 60 | ok: applied, read back, restored, verified |
| 2026-12-04 15:36 | linux.kernel.split-lock-off (helper, root) | 1 | 0 | 1 | ok |
| 2026-12-04 15:36 | linux.vm.max-map-count (helper, root) | 1048576 | already on | 1048576 | ok: no write |
| 2026-12-04 15:36 | linux.sec.dmesg-restrict (helper, root) | 1 | already on | 1 | ok: no write |
| 2026-12-04 15:36 | linux.sec.protected-files (helper, root) | 1 / 2 | 2 / 2 | 1 / 2 | ok |
| 2026-12-04 15:36 | linux.sec.kptr-restrict (helper, root) | 1 | 2 | 1 | ok |
| 2026-12-04 15:36 | linux.sec.ptrace-admin-only (helper, root) | 1 | 2 | 1 | ok |
| 2026-12-04 15:36 | linux.io.scheduler (helper, root) | none / mq-deadline / mq-deadline | already on | same | ok: no write |
| 2026-12-04 15:36 | linux.cpu.tune 1:90 (helper, root) | no_turbo 0, max_perf 100 | 0 / 90 | 0 / 100 | ok |
| 2026-12-04 15:36 | linux.bundle.gaming admin part (helper, root) | 1 / 60 / 1048576 | 0 / 10 / 1048576 | 1 / 60 / 1048576 | ok: applied 2, 1 already on, reverted 2 |
| 2026-12-04 15:36 | helper refuses a user-level tweak | - | refused | - | ok |
| 2026-12-04 15:36 | helper refuses a path as id (`../../etc/shadow`) | - | refused | - | ok |
| 2026-12-04 15:36 | helper refuses governor next to power-profiles-daemon | - | refused | - | ok |
| 2026-12-04 15:36 | helper refuses EPP next to power-profiles-daemon | - | refused | - | ok |

## Read-only checks on the real system (nothing written)

`refusals_and_plans_read_only`, 2026-12-04 (just before 13:51). What the UI would show:

| Tweak | Live state | Right? |
|---|---|---|
| linux.power.profile-performance | not applied (balanced → performance) | yes |
| linux.cpu.governor-performance | refused: power-profiles-daemon manages CPU power | yes |
| linux.cpu.epp-performance | refused: power-profiles-daemon sets the energy preference | yes |
| linux.cpu.tune (lever) | available, range 50–100 %, now 100; plan for `1:90`: only `max_perf_pct` 100 → 90 (power-profiles-daemon leaves turbo and the cap alone) | yes |
| linux.vm.max-map-count | already applied (1048576, Ubuntu default) | yes |
| linux.kernel.split-lock-off | not applied (1 → 0) | yes |
| linux.vm.swappiness | not applied (60 → 10) | yes |
| linux.io.scheduler | already applied: NVMe is on `none`; the two hard disks have no `bfq` loaded, so no write is planned for them | yes |
| linux.net.bbr | refused: tcp_bbr module not loaded | yes |
| linux.sec.dmesg-restrict, linux.sec.syncookies | already applied | yes |
| linux.sec.no-redirects | 4 of 8 pending | yes |
| linux.sec.protected-files | 1 of 2 pending (`fs.protected_fifos` 1 → 2) | yes |
| linux.sec.kptr-restrict, linux.sec.ptrace-admin-only | not applied (1 → 2) | yes |
| linux.sec.rp-filter-strict | not applied (2 → 1) | yes |
| linux.fw.inbound-deny | refused: ufw is enabled | yes |
| linux.amd.x3d-cache | refused: no amd_x3d_vcache device | yes |
| gpu.nvidia.power-max | not applied (180 W → 198 W) | yes (not applied live: GPU power is out of scope) |

## Root-level round trips: done (2026-12-04 15:36)

Run with `tools/live-linux-root.sh` and the sudo password
given through T3's secret prompt (file read by `sudo -S`, deleted after).
Guard idle. All 10 round trips and 4 refusals passed; store entries left: 0.
An independent before/after read of every touched value (sysctls,
intel_pstate no_turbo/max_perf_pct, all disk schedulers) was identical.
The run created `/var/lib/gridlock` (empty store); it did not exist before
and was removed afterwards.

## Not tested live (out of scope on this PC)

Network (BBR, ICMP redirects, rp_filter, syncookies, CAKE shaper, Wi-Fi
power save), firewall (nftables inbound deny, VPN kill switch), VPN, IRQ
affinity (device interrupt routing), NVIDIA power limit / overclock /
application profile file, display layout, debloat / repairs (packages,
services), AMD levers (no AMD hardware). GridLock has no gamemode or
process-priority lever on Linux, and no `vm.dirty_*` tweak.

## Skipped checks

| Date / time | Why |
|---|---|
| 2026-12-03 – 2026-12-04 01:40, every check during the build session | A benchmark workload was running on the PC: guard BUSY, so no live test was started. |
| 2026-12-04 13:52 – 15:25 | Guard idle, but no sudo password yet; root tests ran at 15:36 (see Results). |

## Verification (2026-12-04, Linux, toolchain 1.98.1)

All cargo commands at `nice -n 19 ionice -c3 … -j 4`.

| Check | Result |
|---|---|
| `cargo build --workspace` | ok |
| `cargo test --workspace` | ok: 208 passed (app 3, core 37, gpu 11, platform 157), 2 live tests ignored |
| `cargo clippy --workspace --all-targets` | ok, no warnings |
| `cargo fmt --all --check` | ok |
| `cargo check --workspace --target x86_64-pc-windows-gnu` | ok |
| `cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu` | ok, no warnings |
| Windows exe link | not done: no MinGW, no clang-cl / lld-link here, and `ring` (via ureq/rustls) needs a C compiler for Windows. |
| Advisories (OSV batch query = RustSec data, all 467 locked registry crates) | no vulnerabilities. 3 informational "unmaintained" notices: RUSTSEC-2026-0370 `zvariant` 5.15.1, RUSTSEC-2026-0371 `zbus_names` 4.3.5, RUSTSEC-2026-0372 `zvariant_derive` 5.15.1 (merged into zbus 6). zbus 5 also comes in through egui-winit → accesskit_unix, so moving GridLock's own use to zbus 6 would not remove them; revisit when AccessKit moves. |

## Verification after the security fixes (2026-12-04, Linux, toolchain 1.98.1)

Simulation, fake roots and unit tests only; nothing was applied to this
PC. All cargo commands at `nice -n 19 ionice -c3 … -j 4`.

| Check | Result |
|---|---|
| `cargo build --workspace` | ok |
| `cargo test --workspace` | ok: 234 passed (app 3, core 43, gpu 11, platform 177), 2 live tests ignored |
| `cargo clippy --workspace --all-targets` | ok, no warnings |
| `cargo fmt --all --check` | ok |
| `cargo check --workspace --target x86_64-pc-windows-gnu` | ok |
| `cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu` | ok, no warnings |
| Windows exe link / runtime | not done (as above); see SECURITY.md for the Windows checks |

## Verification for 1.1.0 (2026-12-06, toolchain 1.98.1)

Simulation, fake roots, fixture files and unit tests only. Nothing was
applied to this PC; its Steam and Heroic files were read, never written.
All cargo commands at `nice -n 19 … -j 4` (a game was running).

| Check | Result |
|---|---|
| `cargo test --workspace` (Linux) | ok: 270 passed (app 4, core 43, gpu 11, platform 212), 1 capture test and 2 live tests ignored |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` (Linux) | ok |
| `cargo fmt --all --check` | ok |
| `cargo xwin clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings` | ok |
| Windows test programs under Proton 11.0 wine | platform 192 passed, 1 failed (`windows::anticheat::tests::service_enumeration_is_readable`: wine has 29 services, the test expects a real Windows count; same as 1.0.1); core 41 passed; app 1 passed |
| `gridlock --probe` on this PC | read-only: found Steam (snap) with 1 game and Heroic (Flatpak) with 2 games, and reported GameMode missing while Heroic has it switched on for 2 games |
| Offscreen captures | Game FPS Boost, Game Profiles and System Tweaks on Linux (this PC, read-only) and on the Windows build under wine (simulation) |

Not run: the apt install of GameMode or MangoHud, any write to a real
launcher file, any KDE setting on the live desktop, anything on real Windows.

## Verification for 1.1.1 (2026-12-06)

| Check | Result |
|---|---|
| `cargo test --workspace` (Linux) | ok: 273 passed (app 4, core 43, gpu 11, platform 215) |
| `cargo clippy --workspace --all-targets -- -D warnings`, Linux and `x86_64-pc-windows-msvc` | ok |
| Windows test programs under Proton 11.0 wine | platform 196 passed, core 41, app 1 (the service-count test now passes there too) |
| **Unit tests on real Windows** (GitHub `windows-2025` runner, run 47597983507) | ok: core 41, platform 196. The first run (47597573059) failed 2: anti-cheat service names were matched case-sensitively (fixed), and the watcher test also counted Defender's scan time (now times the hand-off: 1.06 s; verdict 2.11 s) |
| **Live on real Windows: DeBloater winget removal** (same run) | ok: winget listed 50 installed programs; GridLock installed Notepad++, listed it under Installed programs, removed it, confirmed it gone; removing it again reported "not installed"; a runtime, a raw package id and an unknown name were refused |

Not run: the Windows interface on a real Windows PC.

## Verification for 1.1.2 (2026-12-06)

| Check | Result |
|---|---|
| `cargo test --workspace` (Linux) | ok: 276 passed (app 5, core 43, gpu 11, platform 217) |
| `cargo clippy --workspace --all-targets -- -D warnings`, Linux and `x86_64-pc-windows-msvc` | ok |
| Windows platform tests under Proton 11.0 wine | 196 passed |
| **Live as root on Ubuntu 24.04** (GitHub runner, run 47600597067, GameMode 1.8.1) | ok: no `gamemode` group before; install through the helper created it and added the account; membership removed and added back by the group action; group deleted and created again; a second run reported "already in the group"; a call without a caller and one with root as caller were refused |
| By hand on this PC (Ubuntu 26.04, GameMode 1.8.2) | apt left the group uncreated and `gamemoded -t` failed on the governor; after creating the group and adding the account it printed "All Tests Passed!" |

Not run: the "Add me" button clicked in the installed program on this PC (the account was already added by hand).
