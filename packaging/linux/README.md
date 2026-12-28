# GridLock on Linux

The app (`gridlock`) runs as you. Changes that need root go through one
helper binary, started by `pkexec`. The polkit policy has one action per
request kind (`io.github.highimartist.gridlock.apply-tweak`,
`….killswitch-disarm`, `….rollback-all`, …), picked by the helper's first
argument, so the password prompt says what is being asked and shows the
exact request. Every action asks for the administrator password every time
(`auth_admin`).

```sh
cargo build --release -p gridlock-app -p gridlock-helper
./install.sh                 # from the repo root: installs this build (respects CARGO_TARGET_DIR)
./install.sh --uninstall
```

`install.sh` in the repo root is also the one-line installer for releases; it
installs the files in this folder (the polkit policy and the desktop entry).

Without the helper installed the app still runs: detection, monitoring,
security checks and per-user changes (the power profile) work, admin
changes show why they are unavailable.

Try it without touching the system:

```sh
gridlock --sim "$(mktemp -d)"      # every read and write stays inside that new folder
gridlock --probe                   # read-only JSON report of what GridLock sees
```

No systemd service is needed on Linux: every admin tweak is runtime state
(sysfs, sysctl, nftables) that a reboot resets, so there is nothing for a
boot watchdog to guard.

Runtime dependencies (optional, each feature says when it's missing):
`polkit` (pkexec), `nftables` (`nft`), `wireguard-tools` (`wg-quick`),
`power-profiles-daemon`, NVIDIA driver (NVML) for NVIDIA cards.
