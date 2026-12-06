//! Linux switches and levers, and the NVIDIA and per-game settings.

use super::{Explain, x};

pub const LINUX: &[Explain] = &[
    // ── Speed ───────────────────────────────────────────────
    x(
        "linux.power.profile-performance",
        "Your processor runs slower to save power and speeds up when there is work. A power profile tells it how eager to be. Performance tells it to speed up at once and stay fast, like keeping a car's engine at higher revs so it responds the moment you press the pedal. It is the same choice as the power menu of your desktop.",
        "Games and heavy programs that are held back by the processor and not by the graphics card.",
        "The PC uses more electricity and the fans run more often, also when you are only browsing. A laptop's battery empties faster.",
    ),
    x(
        "linux.cpu.governor-performance",
        "The governor is the part of Linux that decides, from moment to moment, how fast each processor core runs. The performance governor always picks the highest speed instead of first waiting to see whether there is work. GridLock only offers it when no other power manager is in charge, because two programs changing the same setting would undo each other.",
        "A PC without a power manager, where a game stutters because the processor is slow to speed up.",
        "More heat and power use all the time. If your desktop has a power profile menu, use the power profile switch: it does the same thing in a tidier way.",
    ),
    x(
        "linux.cpu.epp-performance",
        "Modern processors pick their own speed many times a second. The energy preference is a hint you give them: lean towards saving power, or towards speed. This sets the hint to speed on every core.",
        "Games limited by the processor, on PCs where no power manager already sets this.",
        "The PC uses more power when it is doing nothing. If your desktop has power profiles, use the performance profile; GridLock refuses this switch while a power manager is in charge.",
    ),
    x(
        "linux.vm.max-map-count",
        "Every program asks the system for pieces of memory, and Linux limits how many separate pieces one program may hold. Some games, mostly Windows games running through Proton, need far more than the old limit of about 65,000 and crash or refuse to start when they reach it. This raises the limit to about a million, the number the Steam Deck uses.",
        "Games that crash while loading or close without any message. Ubuntu, Fedora and SteamOS already ship this value, so there it is usually on already.",
        "It makes nothing faster. On a desktop PC there is no real downside.",
    ),
    x(
        "linux.kernel.split-lock-off",
        "A split lock is a clumsy way for a program to reserve a piece of memory, which makes every core of the processor wait for a moment. Recent Linux versions slow such a program down on purpose so its makers notice and fix it. Some older games do it all the time and turn into a slideshow. This switch stops that deliberate slowing.",
        "A game that is strangely slow or stutters on a recent processor, while it ran fine on older Linux versions.",
        "Games that don't use split locks gain nothing. A badly written program can again slow other programs a little, as it could before Linux added the brake.",
    ),
    x(
        "linux.vm.swappiness",
        "When memory fills up, Linux moves parts of programs you are not using to the disk to make room. That disk space is called swap. Swappiness says how early Linux starts doing that. The normal value is 60; this sets 10, so programs stay in memory longer and only go to disk when memory is really short.",
        "PCs with plenty of memory, where a program you switch back to sometimes freezes for a moment while it is read back from disk.",
        "With little memory (8 GB or less) and many programs open, the PC can run out of memory sooner. It does not raise FPS.",
    ),
    x(
        "linux.io.scheduler",
        "The disk scheduler decides in which order programs get to read and write. Fast NVMe drives do that best by themselves, so they get no scheduler. Spinning hard disks get one called BFQ, which makes sure one big copy job doesn't make the whole desktop wait. SATA SSDs are left as they are.",
        "A PC with a hard disk that becomes sluggish while something large is copying, downloading or installing.",
        "On a PC with only an NVMe drive this usually changes nothing, because that is already how it is set. BFQ copies slightly slower in exchange for keeping the desktop responsive.",
    ),
    x(
        "linux.net.bbr",
        "When your PC sends data it has to guess how fast it can go without clogging the line. The usual method speeds up until data gets lost and then brakes hard. BBR, made by Google, measures the real speed and delay of the line and keeps a steady pace. This switch uses BBR for new connections, together with the queue that belongs to it.",
        "Uploads, streaming and file transfers from this PC over Wi-Fi or a busy or unreliable line.",
        "Most game traffic uses a different kind of connection (UDP) and is not affected. It needs the BBR part of the kernel to be loaded; GridLock refuses when it is not.",
    ),
    x(
        "linux.amd.x3d-cache",
        "Ryzen X3D processors with 12 or 16 cores have two groups of cores: one with a very large cache, which most games love, and one that runs slightly faster. This tells Linux to put new work on the group with the large cache first.",
        "Games on a Ryzen 7900X3D, 7950X3D, 9900X3D or 9950X3D.",
        "Programs that prefer raw speed over cache, such as video encoding, can be a little slower. Other processors don't have this switch, so GridLock only offers it where it exists.",
    ),
    x(
        "linux.latency.wifi-power",
        "To save battery, a Wi-Fi adapter naps between packets of data. Waking up takes a few milliseconds, which you notice in a game as a ping that jumps up now and then. This keeps the Wi-Fi adapter awake.",
        "Online games over Wi-Fi with a ping that spikes.",
        "A laptop on battery lasts a little shorter. The setting returns to normal when you reconnect or restart.",
    ),
    // ── Desktop ─────────────────────────────────────────────
    x(
        "linux.kde.baloo-off",
        "Baloo is the part of the KDE desktop that reads through your files so that search can find them by name and by what is in them. After a large download or a game install it can keep the disk and a processor core busy for a long time. This turns that reading off.",
        "PCs where the disk stays busy or the fans keep spinning long after installing or downloading something.",
        "Search no longer finds text inside files, and finds file names only in the folder you are in. Turning it back on makes it read everything again.",
    ),
    x(
        "linux.kde.animations-instant",
        "Windows and menus normally slide and fade for a fraction of a second. This sets that time to zero, so everything appears at once. It is the same as moving the Animation speed slider in System Settings all the way to the right.",
        "People who find the desktop feels quicker without animations.",
        "It is a matter of taste, not speed: games do not run faster. Some people find the desktop jumpy without animations.",
    ),
    x(
        "linux.kde.blur-off",
        "See-through panels and menus blur whatever is behind them, and the graphics chip has to work that out again and again. This turns the blur off.",
        "Old PCs and laptops with a weak built-in graphics chip, where the desktop itself feels slow.",
        "See-through parts become plainly transparent, which can be harder to read. A game in fullscreen is not affected either way.",
    ),
    x(
        "linux.kde.splash-off",
        "After you sign in, KDE shows a logo while it loads the desktop. This skips the logo and shows the desktop while it loads.",
        "A start that feels a little quicker.",
        "Nothing really loads faster; for a moment you may see the desktop appear in parts.",
    ),
    // ── Security ────────────────────────────────────────────
    x(
        "linux.sec.dmesg-restrict",
        "The kernel, the core of the system, keeps a log of what the hardware and drivers are doing. That log can contain memory addresses that help an attacker aim an attack. With this on, only the administrator can read it.",
        "Every PC. Ubuntu has it on already; it is listed here so the hardening score can check it.",
        "To read the log yourself you type sudo dmesg instead of dmesg.",
    ),
    x(
        "linux.sec.syncookies",
        "One way to knock a computer off the network is to start thousands of connections and never finish them, until it has no room left for real ones. With this on, the PC reserves no room for a connection until the other side has proven it is really there.",
        "Any PC on the internet or on a shared network. It is on by default almost everywhere.",
        "",
    ),
    x(
        "linux.sec.no-redirects",
        "A router can tell your PC: send that traffic through this other router instead. On a home or office network nobody needs that, but anyone on the same network can fake such a message and make your traffic pass through their machine. This makes the PC ignore those messages and stop sending them itself.",
        "Laptops on public or shared Wi-Fi most of all.",
        "Only unusual networks with several routers on the same segment rely on these messages.",
    ),
    x(
        "linux.sec.protected-files",
        "Folders such as /tmp are shared by every program and every user. An old trick is to put a file with a predictable name there and wait until a more powerful program writes into it. With this on, the system refuses to write into such a file when it belongs to someone else.",
        "Every PC: it closes an old and well-known kind of attack.",
        "A few very old programs that share temporary files between accounts on purpose can stop working.",
    ),
    x(
        "linux.sec.kptr-restrict",
        "To attack the core of the system it helps to know where things are in its memory. Normally the administrator can see those addresses. This hides them from everyone, so even a program that gained administrator rights has to guess.",
        "PCs where security matters more than developer tools.",
        "Tools that measure where a program spends its time, such as perf, can no longer show the names of kernel functions.",
    ),
    x(
        "linux.sec.ptrace-admin-only",
        "Programs running under your account can normally look into the memory of your other programs. That is how debuggers work, but it is also how malware reads passwords out of a browser. With this on, only the administrator may do it.",
        "Anyone who does not develop software on this PC.",
        "Debuggers (gdb, the debugger in a code editor), some crash reporters and some game mod or trainer tools stop working unless they run as root.",
    ),
    x(
        "linux.sec.rp-filter-strict",
        "Every network packet says where it came from. With strict checking the PC drops a packet when the answer to it would leave through a different network connection than the one it arrived on, because that usually means the sender address is faked.",
        "A PC with one network connection.",
        "With two connections at the same time (cable plus Wi-Fi, or some VPN setups) real traffic can be dropped too. If a VPN stops working after this, turn it off again.",
    ),
    x(
        "linux.fw.inbound-deny",
        "A firewall decides which connections are allowed. This one blocks every connection that someone else starts towards your PC. Everything your PC starts itself, such as browsing, games and updates, keeps working, including the answers that come back. Think of a door that only opens from the inside.",
        "Laptops on networks you don't control, and any PC that does not need to be reachable by other devices.",
        "Other devices can no longer reach this PC: hosting a game, KDE Connect, Steam Remote Play, file and printer sharing and remote desktop stop working until you turn it off. Not offered when another firewall (ufw, firewalld) is already running.",
    ),
    // ── Graphics cards ──────────────────────────────────────
    x(
        "gpu.nvidia.power-max.",
        "Every graphics card has a limit on how much electricity it may draw, and most cards let you raise it a little. With more power available the card can hold its highest speed for longer when a game pushes it hard.",
        "Cards that are held back by their power limit under load. Overclock Suite shows whether yours is.",
        "More heat and fan noise for a gain of a few percent at most. If the card was not held back by its power limit, nothing changes.",
    ),
    x(
        "gpu.amd.power-max.",
        "Every graphics card has a limit on how much electricity it may draw, and the Radeon driver lets you raise it to the highest value the card allows. With more power available the card can hold its highest speed for longer when a game pushes it hard.",
        "Cards that are held back by their power limit under load.",
        "More heat, fan noise and power use for a gain of a few percent at most.",
    ),
    x(
        "gpu.amd.perf-high.",
        "A graphics card changes its speed all the time to save power. Sometimes it is slow to speed up when a game suddenly needs more, which you see as a short stutter. This keeps the card at its highest speed all the time.",
        "Games with short stutters that disappear once the card is busy.",
        "The card stays warm and the fans louder, also on the desktop.",
    ),
    x(
        "gpu.amd.profile-3d.",
        "The Radeon driver has a few presets for how it balances power against speed. This picks the preset meant for fullscreen 3D games, the one AMD's own software chooses when a game starts.",
        "Radeon cards on Linux, where nothing picks this preset by itself.",
        "Slightly higher power use while it is on.",
    ),
    x(
        "gpu.nvidia.fan.",
        "Normally the card decides how fast its fans spin from its temperature. This sets one fixed speed instead, never below 30 percent.",
        "Keeping a card cooler during long sessions, or quieter than the automatic setting when you know it stays cool.",
        "A fixed speed does not react to heat. Set too low under load, the card gets hot and slows itself down to stay safe. Restore, or a restart, hands control back to the card.",
    ),
    x(
        "gpu.nvidia.oc.",
        "Overclocking means running the card's processor and memory a little faster than the factory setting, and letting it draw a bit more power. GridLock only allows small steps inside a careful range for your kind of card, and never changes voltage, which is the part that can damage hardware.",
        "A few percent more FPS when the graphics card is the limit.",
        "Set too high, games crash, freeze or show coloured dots and flicker. That is the sign to go back a step; it does not break the card. The settings are gone after a restart, which is also the way out if the screen misbehaves.",
    ),
    // ── Levers ──────────────────────────────────────────────
    x(
        "linux.cpu.tune",
        "Two simple controls for the processor. Turbo lets cores run above their normal top speed for short bursts. The cap sets the highest speed the processor may use, as a percentage. Real overclocking (multiplier and voltage) is done in the BIOS; GridLock does not touch that.",
        "Turbo off, or a cap of 80 to 90 percent, makes a hot or noisy PC or a laptop cooler and quieter.",
        "Lowering either one makes the PC slower. Neither makes it faster than the factory setting.",
    ),
    x(
        "linux.irq.",
        "Devices such as the graphics card, the network card and USB ports tap the processor on the shoulder whenever they need attention. That tap is called an interrupt. Linux spreads those taps over all cores. Here you choose which cores handle them for one device, so they don't interrupt the cores your game is using.",
        "Smoothing out small, regular hitches on PCs with many cores, mostly for the graphics card and the network card.",
        "On most PCs you will not notice a difference, and a bad choice (everything on one busy core) makes things worse. It refuses while the program irqbalance runs, because that would move them back.",
    ),
    x(
        "linux.latency.cake",
        "When you upload more than your line can carry, the data piles up in your router and everything else, your game included, waits behind it. CAKE is a smart queue: your PC sends slightly less than the line can carry (90 percent of what was measured) and lets small, urgent packets go first, so the pile never forms.",
        "Lag spikes in games or stuttering calls whenever this PC uploads something: a stream, a cloud backup, a file transfer.",
        "Your top upload speed drops by about 10 percent. It only manages traffic from this PC; other devices in the house can still fill the router.",
    ),
];

/// NVIDIA driver settings (both systems), the per-game options and the two
/// installs on Game Profiles.
pub const SETTINGS: &[Explain] = &[
    x(
        "nv.power-mode",
        "Decides whether the graphics card slows down when a scene is easy to draw. On Prefer Maximum Performance it stays at full speed the whole time a game runs.",
        "Games with small stutters when the action goes from calm to busy.",
        "More power use and heat. The average FPS barely changes.",
    ),
    x(
        "nv.vsync",
        "Vertical sync makes the card wait for the monitor before it shows a new picture. Without it you can see a horizontal tear where two pictures meet. With it the picture is whole, but what you do with mouse and keyboard reaches the screen a little later.",
        "On: slower games where a clean picture matters. Off: fast shooters where reaction time matters. With a G-SYNC or FreeSync monitor the usual advice is on here, off in the game, and an FPS limit just under the monitor's refresh rate.",
        "On adds a little delay; off can tear.",
    ),
    x(
        "nv.low-latency",
        "Normally the processor prepares a few pictures ahead for the graphics card. That keeps things smooth, but it means what you see is slightly old. Low latency mode makes it prepare fewer, so your mouse and keyboard reach the screen sooner.",
        "Competitive games in which the graphics card is working at its limit.",
        "Games with NVIDIA Reflex do this better by themselves; use Reflex in the game when it is offered. Newer games (DirectX 12, Vulkan) decide this themselves and ignore the setting.",
    ),
    x(
        "nv.shader-cache",
        "Shaders are small programs a game needs for effects such as lighting. Building them takes time and causes stutter the first time an effect appears. The cache keeps the finished ones on disk so they are ready next time.",
        "Leave it on. Turn it off only while hunting a strange graphics bug.",
        "It uses some disk space.",
    ),
    x(
        "nv.fxaa",
        "Slanted lines in games can look like little staircases. FXAA is a cheap filter that smooths those jagged edges on everything on screen, after the picture is drawn.",
        "Old games that have no setting of their own against jagged edges.",
        "It makes the whole picture a little blurry, text included. Leave it off when the game has its own setting.",
    ),
    x(
        "nv.threaded-opt",
        "Part of the work of drawing a picture is done by the driver, on the processor. This lets the driver spread that work over more than one processor core.",
        "Older OpenGL games on processors with many cores.",
        "Some games get slower or stutter with it; Auto lets the driver decide per game. It only affects OpenGL games.",
    ),
    x(
        "nv.triple-buffer",
        "Keeps one extra finished picture ready while vertical sync is on, so the frame rate doesn't suddenly halve when the card can't quite keep up with the monitor.",
        "OpenGL games with vertical sync on.",
        "It only affects OpenGL games, and only does something together with vertical sync.",
    ),
    x(
        "nv.gsync",
        "G-SYNC lets the monitor show each picture the moment the card has finished it, instead of on a fixed beat. That removes tearing without the delay of vertical sync.",
        "Any game on a G-SYNC or compatible FreeSync monitor.",
        "Turn it off only for a game that flickers with it.",
    ),
    x(
        "nv.aniso",
        "Makes surfaces you look at from an angle, such as a road running into the distance, sharp instead of blurry.",
        "Sharper pictures at almost no cost on any card from the last ten years.",
        "Most games set this themselves; forcing it here can clash with the game's own setting.",
    ),
    x(
        "nv.sharpen",
        "A filter that makes the finished picture crisper by raising the contrast along edges. It works on any game, whatever the game itself offers.",
        "Games that look soft, for example when they run below the monitor's resolution.",
        "Too much gives white outlines around edges and makes grain more visible.",
    ),
    x(
        "nv.osd",
        "Shows a small label on screen that says which graphics technique a game uses: OpenGL or Vulkan.",
        "Checking whether the settings on this page can affect a game at all. They only work for OpenGL games.",
        "It is only for checking; turn it off again once you know.",
    ),
    x(
        "game.gamemode",
        "GameMode is a small helper made by the game company Feral Interactive. While this game runs it asks the system to keep the processor at full speed and to put the game ahead of background programs. When you quit the game, everything goes back to how it was.",
        "Games that are limited by the processor.",
        "Nothing changes when the graphics card is the limit, or when the PC already runs the performance power profile. GameMode has to be installed, and your account has to be in the gamemode group.",
    ),
    x(
        "game.mangohud",
        "MangoHud draws numbers on top of the game: frames per second, how evenly they arrive, temperatures, and how busy the processor and the graphics card are. It measures; it does not make anything faster.",
        "Seeing what a change really did, and finding out whether the processor or the graphics card is holding a game back.",
        "Drawing the numbers costs a tiny bit of performance. A few games with anti-cheat do not accept overlays.",
    ),
    x(
        "game.smooth-motion",
        "NVIDIA Smooth Motion makes the driver add an extra, calculated picture between every two real ones, so movement looks smoother without the game doing more work.",
        "Slower-paced games on an RTX 40 or 50 card that have no frame generation of their own.",
        "The extra pictures are guesses: fast scenes can smear, and your mouse and keyboard don't respond any faster, sometimes slightly slower. Not for competitive shooters.",
    ),
    x(
        "game.gl-threaded",
        "Lets the NVIDIA driver do part of its OpenGL work on a second processor core for this game.",
        "Native Linux games that use OpenGL and keep one core fully busy.",
        "It does nothing for games that run through Proton, because those use Vulkan. A few games get slower with it.",
    ),
    x(
        "gameprofile.fso",
        "Since Windows 10, a fullscreen game is really a borderless window that Windows manages, so that Alt+Tab, overlays and the volume bar appear at once. Microsoft calls this fullscreen optimizations. This turns it off for this one game, which then takes over the screen the old way.",
        "A game that stutters, tears or runs at the wrong refresh rate in fullscreen while other games are fine.",
        "For almost all games Microsoft measured the same or better speed with it on, and Alt+Tab is slower without it. So use it only for a game that has that problem.",
    ),
    x(
        "win.fso.",
        "Since Windows 10, a fullscreen game is really a borderless window that Windows manages, so that Alt+Tab, overlays and the volume bar appear at once. Microsoft calls this fullscreen optimizations. This turns it off for this one game, which then takes over the screen the old way.",
        "A game that stutters, tears or runs at the wrong refresh rate in fullscreen while other games are fine.",
        "For almost all games Microsoft measured the same or better speed with it on, and Alt+Tab is slower without it. So use it only for a game that has that problem.",
    ),
    x(
        "gameprofile.gpu",
        "Many laptops have two graphics chips: a weak one that saves battery and a strong one for games. Windows chooses one for each program, and sometimes chooses wrong. This tells Windows which one to use for this game.",
        "A game that runs far slower than it should on a gaming laptop.",
        "On a PC with one graphics card it changes nothing.",
    ),
    x(
        "win.gpu-pref.",
        "Many laptops have two graphics chips: a weak one that saves battery and a strong one for games. Windows chooses one for each program, and sometimes chooses wrong. This tells Windows which one to use for this game.",
        "A game that runs far slower than it should on a gaming laptop.",
        "On a PC with one graphics card it changes nothing.",
    ),
    x(
        "linux.gaming.install.gamemode",
        "Installs GameMode, a small helper that keeps the processor at full speed while a game runs. It comes from your distribution's own software source, the same place as the rest of your system. GridLock also adds your account to the gamemode group, because without that GameMode is not allowed to change the processor's speed.",
        "It is needed before the GameMode switch of a game does anything.",
        "It does nothing by itself: you switch it on per game. You remove it with your package manager.",
    ),
    x(
        "linux.gaming.install.mangohud",
        "Installs MangoHud, the overlay that shows frames per second, temperatures and how busy the processor and graphics card are while you play. It comes from your distribution's own software source.",
        "It is needed before the MangoHud switch of a game does anything.",
        "Launchers installed as Flatpak or snap cannot see it; they need their own copy, which Game Profiles tells you about. You remove it with your package manager.",
    ),
];
