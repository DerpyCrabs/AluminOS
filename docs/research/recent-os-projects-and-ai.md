# Research · Recent OS projects, AI-built OS attempts, compat layers, build order (agent report, 2026-10-26)

## 1. Recent OS projects: realistic progress

**Redox OS** (Rust microkernel, since 2015, ~11 years). 5,537 commits and 64 contributors in the 12 months to March 2026 ([openhub](https://openhub.net/p/redox-os/)). 2026: Cargo and rustc running on Redox, first MR submitted from inside Redox (Jan); DRM API/GPU memory-mapping work (Mar); real-hardware boot fixes (Apr); GTK3 backend for Orbital and USB gamepads (Jun); io_uring-like API, NUMA, QEMU on Redox without acceleration (Aug) ([Phoronix Jan](https://phoronix.com/news/redox-os-january-2026), [Jun](https://www.phoronix.com/news/Redox-OS-June-2026), [Aug](https://phoronix.com/news/Redox-OS-August-2026)). Sept 2025 priorities split into "Hosted Redox" (VM), "Redox Server", "Redox Desktop" ([Phoronix](https://www.phoronix.com/news/Redox-OS-2026-Plans)). March 2026: policy refusing LLM-generated contributions ([Phoronix](https://phoronix.com/news/redox-os-march-2026)). Status: boots on some laptops, runs a toolchain and ported apps, not a daily driver.

**Asterinas** (Rust "framekernel", Linux ABI). Since May 2022; 5,027 stars; 1,462 commits in 2026; SUSTech/Ant Group/PKU, 50+ contributors ([repo](https://github.com/asterinas/asterinas), [ATC'25](https://arxiv.org/html/2506.03876v1)). 240+ Linux syscalls; ~75K LoC with 10.5K TCB. LMbench geomean 1.08x Linux, Nginx 1.17x, Redis 1.31x, SQLite 0.85x, single-core QEMU. 0.19.0 (2026-10-13) added AArch64 and first self-hosted build on "Asterinas NixOS" ([NixOS Discourse](https://discourse.nixos.org/t/asterinas-nixos-linux-alternative-with-nix-userland/73653)). Caveats: ext2 only, no real-hardware driver story, 2026 target is VMs. **A ~50-person funded effort took 4 years to "runs Nginx/Redis in QEMU."**

**Maestro** (Rust, Linux-compatible, one main author). 2018 start; 135/437 syscalls in 2024; "early stage, highly unstable"; 225 commits in 2026 ([repo](https://github.com/llenotre/maestro), [LWN](https://lwn.net/Articles/956699/)). 7+ years, no desktop.

**Managarm** (C++ microkernel, since July 2016, 7,828 commits, 1,947 in 2026, NGI Zero funded). Runs Weston, kmscon, KDE Plasma 6, Xwayland; drivers for XHCI/EHCI/UHCI, NVMe/AHCI, Intel G45 and NVIDIA Turing+ GPUs, RTL8168/Intel NICs; Mesa ported with few changes because its libc implements Linux APIs ([repo](https://github.com/managarm/managarm), [Mesa MR](https://gitlab.freedesktop.org/mesa/mesa/-/merge_requests/25818)). Best "small team, Linux-API-compatible userland, real desktop" datapoint: ~10 years to Plasma in QEMU.

**SerenityOS** (C++, Dec 2018). Kling left Oct 2024 for Ladybird, which dropped Serenity as a target ([OSNews](https://www.osnews.com/story/139870/andreas-kling-steps-down-from-serenityos-to-focus-entirely-on-the-ladybird-browser/)). Still alive (1,389 commits in 2026). Lesson: the browser was the hardest component and became a separate Linux-hosted project.

**Haiku** (since 2001). R1/Beta 6 Aug 2026 with Firefox builds, NVMM hypervisor, FreeBSD/OpenBSD-derived Wi-Fi/Ethernet; 3,900 open tickets, still "beta" ([release notes](https://www.haiku-os.org/get-haiku/r1beta6/release-notes/)). Wine 64-bit only ([forum](https://discuss.haiku-os.org/t/my-progress-in-porting-wine/11741?page=14)).

**ReactOS** (30 years, 88,000+ commits, alpha). 0.4.15 March 2025 after 3+ years ([Phoronix](https://www.phoronix.com/news/ReactOS-0.4.15-Released)).

**Fuchsia**: desktop "workstation" wound down 2022; full Chrome on Fuchsia killed Jan 2024; ships on Nest Hubs ([9to5Google](https://9to5google.com/2024/01/15/google-is-no-longer-bringing-the-full-chrome-browser-to-fuchsia/)).

**Others**: Essence (solo, dormant since Feb 2025). Theseus (last push Sept 2024; authors found 100% safe Rust impossible for hardware access, [arXiv](https://arxiv.org/pdf/2407.18431)). Hubris (embedded, in production). Xous (Precursor only). Starina → FTL (cloud Linux-compat library microkernel). ToaruOS (solo since 2011, 2.3.2 May 2026, "incomplete").

**Genode Sculpt OS: the closest analogue.** Genode Labs ~9 people, framework since 2006, Sculpt since 2017 ([seL4 Summit 2025](https://sel4.systems/Summit/2025/slides/sculpt-os.pdf)). Feske: "using the system on a daily basis" on an Intel Gen12 Framework laptop ([HN Sept 2025](https://news.ycombinator.com/item?id=45384653)).
- **Drivers**: `dde_linux` wraps unmodified Linux driver code behind generated "lx_emul" dummies; tracks LTS (5.14 → 6.1 → 6.6 → 6.12). Ethernet, USB, Wi-Fi (iwlwifi), audio, TCP/IP, Intel i915, ARM GPUs, WireGuard. Other stacks from iPXE, OpenBSD (audio), NetBSD rump (filesystems).
- **GPU**: Intel GPU multiplexer + Mesa/Iris since 21.10; Alder Lake in 25.11 but clocks stuck below ~1.4 GHz unless RC6 disabled ([Genode 25.11](https://genode.org/documentation/release-notes/25.11)).
- **Legacy software**: Falkon browser native; Seoul VMM for 32-bit Linux guests; VirtualBox 6 port with 3D for Windows/Linux guests. ~60 sandboxes after boot.
- **Limits**: UX immature, steep learning curve.

Calibration: ~9 experts, 18 years, daily-driver experience still leans on VMs plus borrowed Linux drivers.

## 2. "AI-built OS" attempts, 2025-2026

- **VibeOS (Kaan Şenol, aarch64)**: "completely from scratch with Claude Code" over 64 sessions (Dec 2025–Jan 2026); FAT32, TCP/IP + TLS 1.2, GUI, browser, TCC, MicroPython, Doom; QEMU and Pi Zero 2W; 1,538 stars. "Not everything works, some stuff is not even tested" ([repo](https://github.com/kaansenol5/VibeOS)).
- **Vib-OS (viralcode)**: ~25K lines AI-generated C/asm; reviewers found networking, file ops, Doom, note saving all broken ([XDA](https://www.xda-developers.com/someone-tried-an-entirely-vibe-coded-operating-system-and-it-wasnt-great/)).
- **gdoct/vibeos (x86-64)**: most serious. UEFI, higher-half SMP kernel with work stealing, COW fork, signals, futex, ASLR, TCP/IP, UHCI, Linux x86-64 syscall ABI running unmodified musl binaries; "about a week of evening sessions," QEMU only, then stopped ([README](https://github.com/gdoct/vibeos/blob/main/README.md)).
- **ntoskrnl-rs (Matt Suiche, Sept 2026)**: Claude Fable 5 produced a ~5,100-line NT-shaped Rust core booting in QEMU in ~38 active minutes; Opus 4.8 then spent ~8 days adding ~7,400 lines; loads unmodified PE kernel drivers, runs sort.exe/choice.exe; cmd.exe loads but can't run arbitrary commands. QEMU only ([post](https://www.msuiche.com/posts/fable-5-windows-kernel/index.md)).
- **Carlini's C compiler (Feb 2026)**: 16 Opus 4.6 agents, ~2,000 sessions, ~$20K, 100K lines Rust, 99% of GCC torture tests, compiles Linux 6.9; the hard part was "designing the environment in which they worked" ([Register](https://www.theregister.com/2026/02/09/claude_opus_46_compiler/)).
- **Large ports**: Copilot runtime 430K TS → 832K Rust in ~14 weeks for ~$120K with e2e tests as oracle ([Register](https://www.theregister.com/devops/2026/09/18/microsoft_agentically_ports_copilot_runtime_to_rust_for_120k/5297549)); Bun 535K Zig → Rust in 11 days, one engineer, 64 agents; a Codex PostgreSQL rewrite passed only ~1/3 of regression tests ([vonng](https://vonng.com/en/ai/rewrite-pg-in-rust/)).
- **Pushback**: Linux staging rejects LLM patches (Aug 2026); Redox bans them ([Phoronix](https://phoronix.com/news/Linux-Staging-Reject-LLMs)).

**Pattern**: agents reliably produce a QEMU-booting kernel with syscalls, TCP/IP and a GUI in days to weeks. Every project stalls at the same wall: nothing validated beyond "boots in QEMU"; no real-hardware drivers; untested integration bugs. Ports succeed when a pre-existing test suite acts as oracle. An OS has no oracle unless you build it (or adopt Linux's ABI and use LTP/busybox/real binaries).

## 3. Compatibility layers vs. "just run a Linux VM"

- **WSL1 → WSL2**: Microsoft abandoned syscall translation for a VM for "full system call compatibility" and file performance ("up to 20x faster unpacking a tarball, 2-5x faster git clone/npm install") ([MS blog](https://devblogs.microsoft.com/commandline/announcing-wsl-2/)). The long tail (ioctls, /proc, netlink, inotify, io_uring, cgroups) kills translation layers.
- **gVisor**: 350 syscalls, 274 full/partial, 76 unsupported ([gvisor.dev](https://gvisor.dev/docs/user_guide/compatibility/linux/arm64/)). Server containers only.
- **FreeBSD Linuxulator**: "unable to execute most contemporary Linux binaries" per the Foundation's 2025 description ([Foundation](https://freebsdfoundation.org/?p=6945)); ~12 Steam games per user reports ([Phoronix](https://www.phoronix.com/news/FreeBSD-Gaming-2026)).
- **Source-compat** (Redox relibc, Managarm): recompile against your libc; Managarm reached Mesa/Plasma with "not many changes" ([Redox porting](https://redox-os.org/news/porting-strategy)).
- **Wine** needs kernel threads, pthreads libc, mmap/mprotect semantics, X11/Wayland driver, Vulkan for DXVK; on Haiku years of work, still no 32-bit.
- **Chromium/Electron**: FreeBSD's port carried ~1,000 patches, upstream refuses unsupported platforms ([EuroBSDCon 2021](https://papers.FreeBSD.org/2021/eurobsdcon/wolf-porting_chromium.files/wolf-porting_chromium_to_freebsd-slides.pdf)). `--no-sandbox` still needs Ozone, GL/Vulkan or SwiftShader, futexes, shared memory, W^X mmap, GBs of RSS.

**Cut-off**: if the target set includes a modern browser, Electron apps, Steam/Proton, or GPU drivers for anything but Intel iGPUs, the VM wins. Genode still runs Firefox in a VM. Native compat is worth it only for a frozen set: musl-static CLI tools, own Rust apps, maybe Wayland-native GTK/Qt via source-compat.

## 4. Linux-guest window integration, ranked

1. **virtio-gpu cross-domain + Wayland proxy** (Crostini/sommelier, Spectrum wayland-proxy-virtwl): guest buffers as dmabuf, zero-copy to host compositor. Lowest latency, hardest (host virtio-gpu device model with blob resources; crosvm has it) ([crosvm](https://crosvm.dev/book/devices/wayland.html), [Collabora](https://www.collabora.com/news-and-blog/blog/2025/01/15/the-state-of-gfx-virtualization-using-virglrenderer/)). Venus ~63% native in Proxmox test ([pve-devel](https://lists.proxmox.com/pipermail/pve-devel/2025-November/076671.html)).
2. **Qubes GUI protocol**: guest paints into RAM; grant refs over vchan; dom0 maps pages, XShmPutImage; "updates at DRAM speed"; no guest GPU ([Qubes](https://doc.qubes-os.org/en/latest/developer/system/gui.html)). Simplest robust design; a few thousand lines each side.
3. **WSLg**: Weston RDP backend; RAIL copies pixels, VAIL shares memory; GPU via /dev/dxg ([MS](https://devblogs.microsoft.com/commandline/wslg-architecture)).
4. **Looking Glass (KVMFR/IVSHMEM)**: whole-framebuffer, raw latency ~8 µs; not per-window ([docs](https://looking-glass.io/docs/B7/ivshmem_kvmfr)).
5. **SPICE/RDP**: frames of latency; fallback only.
6. **Parallels Coherence / VMware Unity**: VMware dropped Unity by 17.6 as "exceedingly difficult to maintain" ([heise](https://heise.de/-9860230)).

Qubes model first; cross-domain virtio-gpu is 2.0.

## 5. Build order and agent-friendly debugging

- **Sequence** (blog_os, OSDev): freestanding binary, serial + framebuffer text, test harness, exceptions/double faults, timer/keyboard interrupts, paging, heap, scheduler/async, userland ([os.phil-opp.com](https://os.phil-opp.com/)). OSDev: GUI from scratch is "several years"; "my OS will run Windows/Linux programs… it probably won't" ([OSDev](https://wiki.osdev.org/Beginner_Mistakes)).
- **Make the test loop the product.** `isa-debug-exit` (iobase 0xf4) → exit code, 16550 serial to stdio, `-display none`, timeouts, each integration test a separate kernel image ([testing post](https://os.phil-opp.com/testing/)). ntoskrnl-rs used this. Carlini: the harness is the bottleneck, not model IQ.
- **Adopt a Linux ABI subset early** so real binaries (busybox, LTP, musl tests) are an oracle; gdoct/vibeos and Asterinas got leverage from this.
- **Determinism**: QEMU record/replay (`-icount shift=auto,rr=record`) plus gdb reverse-step via snapshots; no USB replay ([QEMU](https://www.qemu.org/docs/master/system/replay.html)).
- **Hardware**: dedicated test box with PXE/HTTP boot, serial-over-USB, USB-controlled power switch, camera on screen; treat as a CI runner. Panic path dumps over serial first.
- **Avoid the death spiral**: don't write drivers for anything untestable in QEMU first (virtio, XHCI, NVMe, AHCI are emulated); borrow drivers or push them into the VM.

## Realistic expectations for one person plus agents

- **6 months**: QEMU-only x86-64 kernel with SMP, paging, Linux-subset syscalls running static musl binaries, virtio drivers, software-rendered compositor, reproducible test rig. Real hardware: UEFI boot + serial + XHCI keyboard + NVMe on one chosen box.
- **12 months**: a Linux guest displaying windows on your compositor via shared memory; Intel iGPU modesetting natively; Wi-Fi only via dde_linux-style port or dongle. Daily-driving not plausible.
- **24 months**: Genode-like shape: native shell, terminal, own apps; browser, IDE, Steam in the VM; maybe Mesa via source-compat on Intel. Native Chromium, Wine, or NVIDIA drivers remain out of reach; Haiku (25 y), ReactOS (30), Redox (11), Managarm (10) haven't finished them either.
