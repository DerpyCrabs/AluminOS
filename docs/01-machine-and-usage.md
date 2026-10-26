# 01 · The machine, what runs on it, what breaks

Survey taken 2026-10-26 on `lunarempire` (Omarchy / Arch, kernel 7.2.8-omarchy, Hyprland).
This is the concrete target AluminOS has to run on and the workload it has to carry.

## Hardware

| Part | Detail | Driver burden for a new OS |
|---|---|---|
| CPU | Intel i7-13700K, 8 P + 8 E cores, 24 threads, VT-x (vmx), AVX2, AES, SHA-NI, no AVX-512 | Hybrid scheduling (P/E). VT-x present, so a KVM-class hypervisor is possible. |
| RAM | 64 GB; 62.5 GB zram swap + 125 GB btrfs swapfile for hibernation | Nothing special |
| GPU | NVIDIA RTX 4090 (AD102), nvidia-open-dkms 615.78, CUDA, NVENC used heavily | **The** blocker. See 02. |
| Displays | 3 × 3840×2160: LG UltraGear on HDMI-A-1 @120 Hz, two LG HDR 4K on DP-1/DP-2 @60 Hz, all at scale 1.6 | Mixed refresh, fractional scaling, HDMI 2.1 4K120 is NVIDIA-firmware-dependent |
| iGPU | UHD 770 in the CPU; board has HDMI/DP for it; currently unused | Candidate for a “control plane” display that does not depend on NVIDIA |
| Storage | Samsung 9100 PRO 4 TB PCIe 5 (root btrfs + NTFS data), 990 PRO 2 TB (ext4 backups), 970 EVO Plus 2 TB (NTFS) | NVMe is easy. NTFS volumes are Windows dual-boot leftovers. |
| Network | Intel Killer E3100X 2.5 GbE (igc), Intel AX211 Wi-Fi 6E + Bluetooth (CNVi, iwlwifi) | igc medium; iwlwifi+BT very hard, keep in Linux |
| USB/TB | Intel 700-series xHCI 20 Gb/s, Thunderbolt 4 Maple Ridge (NHI + USB controller) | xHCI medium, Thunderbolt hard, leave to Linux initially |
| Audio | Intel HDA (no codecs found on one controller), NVIDIA HDMI audio, USB: FiiO BTR17 DAC, Comica VM30 mic, generic USB audio | USB Audio Class is medium; HDA/HDMI audio lower priority |
| Input | ZMK Slimboard (user-built, QMK/ZMK), NuPhy Air60 V2 dongle, G-Wolves HSK Pro mouse, DualShock 4 (hidraw, motion, touchpad) | USB HID: easy. DS4 needs its own HID report parser. |
| Misc | ASRock LED controller (HID), Powercom HID UPS (NUT), Bluetooth audio sink attempts fail (avdtp “host is down”) | Ignore / Linux |
| Firmware | AMI UEFI 2.8, Limine bootloader, IOMMU **off** (0 groups) | Must enable `intel_iommu=on` in BIOS/kernel before any VFIO work |

## Software inventory (238 explicit packages, 1255 total)

Grouped by what it says about the workload:

- **Development, dominant.** VS Code, Zed, Cursor, Claude Desktop, Claude Code, Codex desktop, T3 Code, opencode, lazygit, lazydocker, docker, mise (node 26), bun, pnpm, Rust (several Rust/Axum servers in Projects), .NET runtime, Ruby, Python, LLVM/clang, CUDA, tree-sitter, tmux, nvim (Omarchy), msedit. Shell history is dominated by `sudo`, `cd`, `ls`, `npm`, `git`, `bun`.
- **Browsers.** Google Chrome (primary; many PWAs: TeleVecha, Media Server workspace, Mainsail 3D printer), Chromium.
- **Media.** mpv (+ VSR, + mpris), yt-dlp, OBS, gpu-screen-recorder (NVENC AV1/HEVC), kdenlive, imv, Pinta, ImageMagick, ffmpeg via libavcodec in own projects, own media server (Rust + Effect web UI + Qt WebEngine desktop client).
- **Games.** Steam (73 GB: Timberborn, PEAK, Don't Starve Together, WoT Blitz, Proton Experimental …), Lutris, umu-launcher, wine-staging, Moonlight (game streaming client), DualShock 4.
- **Remote / virtualisation.** FreeRDP, Remmina, own hypr-rdp (RDP server for Hyprland), hypr2web (screencopy → CUDA → NVENC → WebRTC), rdp2web, QemuWeb/QemuNative (QEMU D-Bus display → shared memfd scanout, NVENC H.264 to browser; native winit/softbuffer viewer), qemu-user-static, docker + nvidia-container-toolkit, sing-box/xray proxies, openconnect VPN.
- **Local AI.** LM Studio, CUDA, tensorfold-rs (GLM inference on 3 DGX Sparks), DerpShadow (personal desktop agent sensing Hyprland IPC, grim, PipeWire monitor, gpu-screen-recorder), SparkSwarm (agent board), hermes-desktop, grok-bot.
- **Productivity / other.** LibreOffice, Obsidian, Anki, Xournal++, Signal, Telegram, evince, nautilus, PrusaSlicer, OpenSCAD, Mainsail (3D printing), fcitx5 with Chinese (chewing, pinyin), Japanese (mozc), Korean (hangul) input, Russian locale/timezone (MSK).
- **Omarchy stack.** Hyprland + aquamarine, quickshell bar, uwsm, SDDM, xdg-desktop-portal-hyprland/gtk, PipeWire/WirePlumber, hyprsunset, swayidle, limine, btrfs with zstd.

Current session at survey time: 810 processes, 28 GB RSS used, 7.5 GB in zram. Biggest residents: several JVMs (~1.2 GB + 850 + 716 + 662 + 597 MB), bun servers (800 + 750 MB), Chrome (~15 processes × 300–700 MB), VS Code ×3 windows, Steam (~1.7 GB across steamwebhelper), quickshell 571 MB, Hyprland 856 MB, T3 Code, Claude Desktop, own media server ×2, uvicorn. Six Hyprland workspaces in use, spread over three monitors.

Takeaway: the real workload is **Chromium-engine apps (Chrome, Electron ×4, Qt WebEngine), JVMs, Node/Bun servers, Rust toolchain, Steam/Proton, mpv, CUDA**. Almost none of that is “Linux-native UI”; it is web engines and runtimes that happen to sit on Linux. That shapes the compatibility strategy in 03.

## Frequent problems found in the journal (last 7–30 days)

1. **Root filesystem at 97 %** (953 GB of 998 GB; btrfs data chunks 98.3 % used). ~467 GB in `~/Work`, 150 GB `~/.local/share` (Steam 73 GB), 147 GB `~/Projects`, 87 GB `~/.cache`, 50 GB Downloads, multi-GB video files loose in `~`. This will start producing ENOSPC in builds soon.
2. **NTFS automounts fail at every boot.** `/mnt/trash` (96 failures/7 d) and `/mnt/data` (24): ntfs3 refuses dirty volumes (“volume is dirty and force flag is not set”). Needs `chkdsk` from Windows or the `force` mount option. `/mnt/offline-backup` times out as expected when the disk is unplugged.
3. **Hyprland core dumps at every boot** (5 in 30 d) are the **SDDM greeter’s** Hyprland (uid 962) crashing in aquamarine’s DRM backend destructor on `exit()`. Harmless to the session, but it is a sample of the ecosystem fragility: compositor teardown bug in the backend library.
4. **derp-media-client aborts at every login** (5 in 30 d): Qt fatal “no platform plugin could be initialized”. The user service is `After=graphical-session-pre.target` but WAYLAND_DISPLAY is not yet imported when it starts. Classic Wayland-session environment race.
5. **node core dumps** (7, mostly 18–19 Oct, node 26.12 via mise) and one electron crash during T3 Code development. Expected dev churn.
6. **Service failure noise** at every boot: hermes-gateway, inbox-spark-tunnel, sparkdash-tunnel exit-code failures; NUT `upsd` maxconn warnings; NvPCR (TPM measurement) errors from systemd; duplicate fcitx5 D-Bus service file.
7. **Bluetooth A2DP** connection attempts to a sink fail (“Host is down”) repeatedly.
8. **Memory pressure** is real: zram holds 7.5 GB compressed to 2.2 GB; 42 OOM-related journal lines in 30 d (no confirmed kills of foreground apps).
9. No GPU Xid errors, no kernel panics, no filesystem errors. Hardware is healthy; the problems are all in the software stack above the kernel.

## The problems the user named

1. **UI.** Own desktop tooling over Wayland needs hacks around Wayland, PipeWire, xdg-desktop-portal. Evidence in the tree: Qt WebEngine shell as the only way to get native windows for a web UI; systemd env-import dance for Wayland; screencopy only works when DPMS is on; Hyprland IPC socket scraping for window state; `grim` for screenshots; PipeWire monitor-sink capture gated by level thresholds; Electron apps (Hermes) fighting the compositor over always-on-top and tray; tray requires a StatusNotifier host; accessibility needs an ABI-pinned Hyprland plugin.
2. **App bugs caused by Linux APIs.** Electron/Chrome IME with text-input-v3, Qt platform plugin selection, fractional scaling, portals for screen share, clipboard managers needing privileged protocols.

The AluminOS design has to make these categories of bug structurally impossible rather than patched.
