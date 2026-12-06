# GridLock: what the tests say

Written by Claude Fable 5.2 for GridLock 1.1, 6 December 2026.

GridLock 1.1 checks every switch on the Game FPS Boost and Game Profiles
pages against vendor documentation and published tests. This file lists the
result and the sources. The same text is shown in the app next to each switch
(`crates/gridlock-platform/src/evidence.rs`, `games/mod.rs`, `winprofile.rs`).

Nothing here was benchmarked by GridLock's author. These are other people's
measurements and the vendors' own documents. Your PC can differ: the proof
run on the Game FPS Boost page measures a change on your own hardware.

## The four labels

| Label | Meaning | In "Boost everything" |
|---|---|---|
| measured gain | A gain that shows up in controlled tests on ordinary hardware | yes |
| helps in some cases | Helps on some hardware or in some games, little or nothing elsewhere | yes |
| fixes a problem | Fixes a crash, stutter or slowdown some games have; no general gain | yes |
| no measured gain | No controlled test shows more FPS | no |

No switch earned "measured gain". That is the honest result: on a current PC
there is no hidden setting that makes every game faster.

"Boost everything" used to turn on every switch on the page. From 1.1 it
turns on only the first three groups: 5 switches on Windows (3 on a Ryzen X3D
with two chip halves) and 3 on Linux. The others stay available one by one.

## Windows

| Switch | Label | What the sources show |
|---|---|---|
| Windows Game Mode | helps in some cases | Under 1% on a fast PC. 2–4% and better 1% lows on mid-range PCs with other apps open. One test measured a small loss on a CPU-limited PC. [MakeUseOf, month-long test](https://www.makeuseof.com/i-tested-windows-game-mode-for-month-what-benchmarks-actually-showed/), [MakeUseOf, CPU-limited case](https://www.makeuseof.com/disabled-game-mode-gained-back-cpu-performance-didnt-know-lost/), [fpstweak](https://fpstweak.com/blog/windows-game-mode-on-or-off) |
| Background recording off (both rows) | helps in some cases | Only matters if recording was on; Windows then encodes video while you play. Windows capture settings; [Microsoft Q&A](https://learn.microsoft.com/en-us/answers/questions/2720830/how-can-i-turn-background-recording-on-for-games-i) |
| Hardware-accelerated GPU scheduling | helps in some cases | 0–2% on its own. Required for DLSS Frame Generation. [fpstweak](https://fpstweak.com/blog/hardware-accelerated-gpu-scheduling-on-or-off), [The Infobits](https://www.theinfobits.com/hardware-accelerated-gpu-scheduling/); CD PROJEKT RED support page on Frame Generation |
| High Performance power plan | helps in some cases | 0–3% against Balanced, often inside the margin of error. [dtptips](https://dtptips.com/windows-high-performance-vs-balanced-power-plan-which-is-better-in-2025/), [ThourCS2, CS2 test](https://x.com/ThourCS2/status/1877756064185065922) |
| Fullscreen optimizations off (global) | no measured gain | Microsoft measured equal or better performance with them on. [Microsoft DirectX blog](https://devblogs.microsoft.com/directx/demystifying-full-screen-optimizations/) |
| SystemResponsiveness, network throttling, Games task priorities | no measured gain | Microsoft documents that values under 10 are treated as 20, that "GPU Priority" and "SFIO Priority" are not used, and that few programs register with this scheduler. [Microsoft Learn, Multimedia Class Scheduler Service](https://learn.microsoft.com/en-us/windows/win32/procthread/multimedia-class-scheduler-service) |
| Win32PrioritySeparation | no measured gain | No published before/after benchmark found (checked December 2026) |
| Power Throttling off | no measured gain | The program in front is never throttled |
| Mouse acceleration off, Game Bar popup off | no measured gain | Not performance settings |
| Visual effects, transparency | no measured gain | No published benchmark found; the desktop is not drawn while a game runs fullscreen |

Per game (Game Profiles):

| Setting | Label | What the sources show |
|---|---|---|
| Fullscreen optimizations off for one game | fixes a problem | Microsoft's own advice for a game that stutters or lags with them. [Microsoft DirectX blog](https://devblogs.microsoft.com/directx/demystifying-full-screen-optimizations/) |
| Graphics card per game | helps in some cases | Only on PCs with two graphics chips |

## Linux

| Switch | Label | What the sources show |
|---|---|---|
| Performance power profile, performance governor, EPP performance | helps in some cases | Gains depend on the game and CPU: largest when the processor is the limit. Phoronix, GameMode and P-State tests (2018): [first look](https://www.phoronix.com/news/GameMode-Initial-Look) |
| vm.max_map_count raised | fixes a problem | Stops crashes in games that map many memory areas. Fedora change IncreaseVmMaxMapCount; SteamOS default |
| Split-lock slowdown off | fixes a problem | Since kernel 5.19 Linux slows a program on every split lock; some games take them. [Phoronix](https://www.phoronix.com/news/Linux-Splitlock-Hurts-Gaming), [LWN](https://lwn.net/Articles/911219/), [kernel list](https://lore.kernel.org/all/Y6BD9W7hk4CjhSdh@hirez.programming.kicks-ass.net/T/) |
| NVIDIA power limit to maximum | helps in some cases | Only when the card is held back by its power limit |
| Swappiness 10 | no measured gain | Changes when memory is swapped, not how fast a game renders |

Per game (Game Profiles):

| Option | Label | What the sources show |
|---|---|---|
| GameMode | helps in some cases | Phoronix traced the gains to the performance CPU governor. [Phoronix](https://www.phoronix.com/news/GameMode-Initial-Look) |
| MangoHud | measuring tool | An overlay; it does not make a game faster |
| NVIDIA Smooth Motion | generated frames | The driver inserts generated frames: a higher counter and smoother motion, not a faster game and not less input delay. RTX 40 series and newer, Vulkan. [NVIDIA driver README](https://download.nvidia.com/XFree86/Linux-x86_64/620.73.04/README/nvpresent.html) |
| Threaded OpenGL (NVIDIA) | helps in some cases | NVIDIA: helps CPU-limited OpenGL programs, can slow others, off by default. NVIDIA driver README, OpenGL environment variables |

## Not offered on purpose

| Advice | Why GridLock leaves it out |
|---|---|
| CPU security mitigations off | Almost no difference on Intel Raptor Lake, often slower on Ryzen 7000, and it removes Spectre protection. [Phoronix, Raptor Lake](https://www.phoronix.com/review/raptor-lake-mitigations), [Phoronix, Zen 4](https://www.phoronix.com/review/amd-zen4-spectrev2) |
| NTSYNC as an FPS tweak | Proton 11 uses it by itself. Against fsync, user tests show no consistent difference. [CachyOS forum comparison](https://discuss.cachyos.org/t/proton-cachyos-ntsync-and-fsync-comparison-update/7932) |
| Transparent huge pages "always" | One blog measured 8% in one game; no frame-time test under Proton. [patshead.com](https://blog.patshead.com/2023/02/enabling-transparent-hugepages-can-provide-huge-gaming-performance-improvements.html), [Phoronix, madvise vs always](https://www.phoronix.com/review/thp-madvise-always/2) |
| Every service to Manual, timer resolution tools | Stopped services use no CPU time; timer requests have been per-program since Windows 10 2004 |
| Memory and scheduler sysctl lists | No before/after measurements |
| The undocumented `__GL_SHADER_DISK_CACHE_SKIP_CLEANUP` | Not in NVIDIA's README |

## Readiness checks

| Check | Source |
|---|---|
| The Steam snap is not supported by Valve | [GamingOnLinux, January 2024](https://www.gamingonlinux.com/2024/01/valve-seeing-increasing-bug-reports-due-to-steam-snap-other-methods-recommended/), [OMG! Ubuntu](https://www.omgubuntu.co.uk/2024/01/valve-dont-recommend-ubuntu-steam-snap) |
| The Steam snap carries its own GameMode and MangoHud | [Ubuntu Discourse, Steam snap status](https://discourse.ubuntu.com/t/steam-snap-status-improvements/39796), [GamingOnLinux](https://www.gamingonlinux.com/2023/11/canonical-detail-a-whole-lot-of-steam-snap-improvements/) |
| Flatpak launchers need the MangoHud add-on | Flathub lists `org.freedesktop.Platform.VulkanLayer.MangoHud` for runtime 26.08 (checked 6 December 2026) |

## New switches in 1.1 that are not about FPS

The KDE desktop switches were checked against the settings schemas Plasma 6
installs in `/usr/share/config.kcfg` and, for file indexing, the key names in
`libKF6Baloo`. The six Windows switches were checked against Chris Titus
Tech's WinUtil (`config/tweaks.json`, MIT licence), Microsoft Learn (Windows
Update for Business deferral policies) and NVIDIA's support page on
multiplane overlay.

## Please confirm

These could not be verified here:

1. No page of GridLock has been used on a real Windows PC. The Windows build
   was tested under Wine with a simulated system; its unit tests and the
   DeBloater's winget removal ran on a Windows Server 2025 machine (1.1.1).
2. The per-game options were tested on copies of launcher files, not by
   starting a game. Whether GameMode inside the Steam snap engages for a game
   was not measured on this PC.
3. The KDE switches were tested on fake settings files. Their effect on a
   running Plasma session was not tried.
4. The CD PROJEKT RED page and the Fedora change are cited by name; their
   links were not re-opened for this file.
5. The percentages above are the sources' numbers, not measurements made for
   GridLock.

Written by Claude Fable 5.2.
