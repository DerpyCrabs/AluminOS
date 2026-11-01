# AluminOS · Goal for autonomous development

## Current priority (2026-11-01)

Fix demonstrated bugs and performance problems; feature work is stopped.
Keep raw audits, research, measurements and run reports in ignored `target/` or
`artifacts/`. Commit working code and necessary regressions in cohesive batches;
keep documentation to short contracts, usage and reproduction instructions.

### Ladybird bug fixes (2026-11-01)

The user authorizes Ladybird patches for demonstrated engine bugs reproduced
in native Linux Ladybird. Check the relevant web standard and compare the same
minimal reproduction in Chromium; a browser difference alone is not proof of
nonconformance. Keep one GitHub-ready English issue draft per bug in
`ladybird-bugs/`, with a title, description, reproduction, expected/actual
behavior, tested revision, and standards references. Keep deterministic repro
files beside the draft and generated results under ignored `target/`.
Add a regression and a focused patch for each confirmed bug. This supersedes
older blanket prohibitions on browser-engine edits for this scope; unrelated
algorithm substitutions and benchmark-specific changes remain prohibited.
Native Linux reproduction on this desktop is authorized without a VM.
New harnesses and orchestration use Bun and TypeScript; use ts-rs for shared
Rust/TypeScript contracts instead of adding further Python runner layers.

## Active continuous improvement goal (2026-10-31, latest request)

Continue four parallel T3 Code GPT-6.1 Sol implementation workflows, each in
its own worktree and dedicated remote source tree: performance/scheduling on
Spark1, workspace UI/themes on Spark2, derp apps/server integration on Spark3,
and QEMU drivers/resolution on mind. The coordinator owns review and integration.
Prioritize improvements continuously; the earlier bounded-work and pause
instructions below are historical and do not stop this goal.

Fix bugs and omissions; bring the desktop toward the reference derp workspace
experience and support its themes; support both a genuinely in-OS server and
an external server; close demonstrated QEMU device/display gaps; and improve
measured performance, frame/input scheduling and explicit buffer completion.
Ladybird rendering/input loop integration changes are authorized by this request,
with browser semantics and reproducible native inputs preserved. Keep the
single process, shared address space and privilege level, direct typed services
and absence of security boundaries. Do not edit the reference
`~/Projects/derp-media-server`.

All executable tests and guests run remotely: ARM on the Sparks, x86 on mind.
Preserve personal services and failed runs. Require executable regressions,
actual interaction/rendered checks and matched measurements for performance
claims. The architecture alone does not establish superiority over Linux.
Review each batch before integrating ordinary single-parent commits on main,
then notify remaining agents to rebase and repeat affected checks. The full
goal remains open until integrated ARM/x86 behavior satisfies the request;
component passes and an unavailable in-OS backend are not full acceptance.

## Active UX baseline goal (2026-10-31, latest user request)

The bounded baseline is now recorded in
[tests/desktop-ux/RESULTS.md](tests/desktop-ux/RESULTS.md), with real failures and
remaining unattempted actions separated. All owned baseline guests and services
are stopped. This run authorizes no visible local-desktop launch.

Establish a repeatable performance and stability baseline for a substantial
desktop workflow on ARM/KVM and x86/KVM. The goal and acceptance contract are
in [tests/desktop-ux/GOAL.md](tests/desktop-ux/GOAL.md). This authorizes the
bounded workload, tooling validation and measurements; earlier instructions
to stop timing experiments do not prohibit this requested baseline.

**Runner ownership:** `mind` (`ssh mind`, x86-64) is the x86 test machine.
Spark1, Spark2 and Spark3 run ARM tests only. Do not run x86 guests or executable
x86 tests on the Sparks. Preserve their historical x86 artifacts. The user's
local desktop is a coordinator, not a test runner; do not launch guests, run
test binaries, change its display, or touch personal services there.

**Subagent integration:** apply reviewed changes and create ordinary
single-parent commits on `main`. Do not integrate subagent branches with Git
merge commits.

Use the same ordered UX actions and immutable fixture data on both targets.
Record architecture-specific native inputs, profile/instrumentation differences,
QEMU/KVM, firmware, devices, geometry, clocks and backend identities explicitly.
Verify actual interaction and rendered content; transport acceptance, readiness
markers and caret movement alone are insufficient. Preserve failures and produce
an actionable baseline before starting unrelated optimization work.

## Active execution scope (2026-10-31)

The latest user request supersedes the earlier ARM-only validation restriction:
provide **x86 feature parity as well as ARM**, including the shell, apps,
audio/video, devices and display/input behavior. The three isolated Spark lanes
are ARM-only; `mind` is the x86 KVM runner. Finish the bounded current tasks
and parity fixes, then **pause the
persistent goal and leave the OS running locally**, as requested. Do not resume
unrelated performance or bootstrap experiments while completing this handoff.
Spark1, Spark2 and Spark3 are all authorized for development, builds and tests.
Use isolated work/output directories and preserve existing personal services.
Preserve the single process, shared address space and privilege
level; do not add security boundaries, Linux, Wayland or portals to the guest.

The visible handoff failed again: mouse clicks appeared to be ignored despite
isolated passes. A VM freeze has not been established.
No owned visible VM is running. Continue only off-desktop reproduction and the
requested mouse-input repairs; do not launch another visible VM until the
user explicitly asks. A ready marker, populated frame or isolated pass does not
qualify the failed delivery. Preserve every failed run and keep the broader goal
paused outside these repairs.
The user has stopped further freeze-reproduction and timing experiments. Fix
the concrete input/lifecycle and rendering hot-path defects already identified;
use focused regressions and consolidate the build instead of repeating old runs.
All test execution, including unit tests and expected-failure binaries, belongs
on the remote architecture's runner: ARM on Sparks, x86 on `mind`.
Local negative tests produced desktop crash notifications;
do not run more tests locally or alter desktop/core-dump/notification settings.
Remove OS-introduced application/count/byte/time ceilings, using fallible owned
storage and backpressure rather than larger constants. Retain real protocol,
representation, hardware and ownership checks. Primary OS frontend port policy
changes use a separate authenticated native-capacity candidate; original inputs
remain preserved and LibWeb/LibJS/Skia algorithms stay unchanged.

The desktop must use the user's existing local app server on port3001, with a
configurable external HTTP(S) server. The current host gateway is a client path,
not a guest-hosted server. Guest-hosted server support remains unfinished.
All guest UI must be rendered by Ladybird, including currently Rust-rendered
chrome/preedit fallbacks; those are known unmet requirements. Mouse input
comes first; UI migration is not a reason to delay that repair.

KVM, actual framebuffer/display pixel equality, geometry/resource admission and
app startup have scoped isolated results. They do not establish that the original
ignored-click failure is fixed. Genuine audio extent, intermittent secondary app readiness,
clipboard/feed and full media lifecycle also remain open. See
`board/qemu-q35/input-qemu/README.md` and `tests/x86-platform/README.md`.

The work comprises correctness and missing functionality; a Ladybird-rendered
desktop shell with panel, decorations and composed browser content; EffectWeb
and Effect for new web UI; derp-media-server application integration without
editing that reference project; needed QEMU drivers and dynamic display modes;
and measured performance and UI/UX improvements. UI-specific Ladybird embedding
must be separate from unchanged browser-window engine behavior. Historical
browser/benchmark semantics restrictions still apply to browser windows.

### CPU video presentation exception (2026-10-31)

The user explicitly authorized a narrowly reviewed CPU presentation port fix in
a **new, separately built Ladybird candidate**. Use distinct authenticated
candidates and native objects for each architecture; ARM inputs are not x86
inputs. The current pinned CPU port
decodes video but cannot present its YUV frames. This exception permits the
source changes needed to convert/present those decoded frames on the CPU; it
does not permit implementation wrappers, replacement decoders, changes to frame
scheduling or unrelated browser behavior. Preserve the original candidate and
its evidence. Keep other engine/dependency inputs byte-identical, record every
changed source and archive member, and qualify conversion correctness plus real
video rendering before proposing promotion. Existing archive-identity rules
continue to apply outside this explicit presentation exception.

The parent reviews and integrates completed worker commits, then notifies the
other workers to rebase and repeat affected verification. Runner assignments,
shared-file ownership and full-request acceptance are recorded in
[the integration plan](docs/08-parallel-arm-integration.md). This scope update
does not claim implementation or acceptance of any of those outcomes.

## Current execution instructions (2026-10-28)

The active user goal is ARM/KVM SMP native execution and in-process parallel
Ladybird on spark-3. This supersedes the earlier x86-only restriction and the
older requirement to implement x86 SMP before ARM consumers. Preserve x86
sources; x86 may remain single-CPU behind shared interfaces, with an expiring
HACKS entry. Use spark-1/spark-2/spark-3 for builds (nightly-2026-10-26, at most eight
jobs). Ladybird/dependency
archives, mlibc pin and official Speedometer tree must remain byte-identical.
The six ordered red-green guest gates and comparison requirements are recorded
in tests/runtime-performance/smp/PLAN.md. Section 8 still applies.

## Browser semantics clarification (2026-10-29)

The user reaffirmed that Ladybird need not parallelize work it keeps on its
owner. Remove OS limitations on existing application threads; do not replace
browser algorithms/plugins or add application workers merely to increase
parallelism or benchmark scores. Byte-identical archives alone are insufficient
if a link wrapper substitutes the browser's implementation. The experimental
ImageCodec replacement and install wrapper are withdrawn from active source and
acceptance. Retain honest profiles for owner-local decoder/application work.

## Original scope override (2026-10-26; execution instructions above supersede runner/target restrictions)

The owner's current instruction supersedes older x86-only and real-hardware
plans below and in `docs/`. The acceptance demo must run on **both** aarch64
QEMU virt/KVM (primary, spark-3) and x86-64 QEMU q35/KVM (`mind`), with spark-1
also available for development, builds and tests. No real hardware, GPU
passthrough or hypervisor work in this phase.
Limine boots both; discovery is ACPI through uACPI, never device tree or fixed
probe addresses. Only `arch/aarch64`, `arch/x86_64` and board modules contain
architecture-specific runtime code. Use 4 KiB pages. Implement both backends
for interrupts, timers, memory attributes and SMP before consumers depend on
those interfaces. All shared-memory/MMIO publication must be ARM-correct.
A native Ladybird window must browse a real host-served HTTPS page, use the
system IME and clipboard, and pass one-command end-to-end verification on both
targets. A boot self-test is not that demo. Performance claims require measured
Linux-guest comparisons under identical QEMU settings. See `ARCHITECTURE.md`
and `HACKS.md` for the implemented scope and temporary bootstrap limitations.

---

This file is the contract for AI agents working on AluminOS. Read it first every session. Design background: `docs/02-design-direction.md`, porting approach: `docs/05-porting-layers.md`, test platform: `docs/06-test-platform-and-hardware-portability.md`.

## 1. North star

**Boot AluminOS in QEMU, open a windowed desktop, launch the Ladybird browser as a native AluminOS application, and browse a real HTTPS page.** All in QEMU. No real hardware in this phase.

Acceptance demo (must be reproducible by one command, `cargo xtask demo`):

1. `qemu-system-x86_64` boots the AluminOS image from UEFI (Limine) in under 5 s with KVM.
2. A desktop appears with a shell: at least two windows open (a terminal and a settings/info panel), movable, resizable, focusable, with decorations drawn by the shell.
3. Ladybird opens in a third window from the shell's launcher. It loads `https://` a page served by the host over user-mode networking, with TLS, images, CSS layout, and JavaScript executing.
4. Text typed in the URL bar passes through the system IME component (at least Latin and a pinyin test engine). Copy from the terminal, paste into Ladybird, and back.
5. `cargo xtask test` is green: unit tests, integration tests (each its own kernel image), conformance suites, snapshot-image tests, benchmarks within thresholds, architecture checks.
6. Kill the Ladybird WebContent component from the terminal; the shell and other windows survive; Ladybird shows an error tab and can reload. Kill the terminal component; it restarts.

## 2. Why Ladybird

Ladybird is a modern C++23 browser engine (LibWeb, LibJS, LibGfx on Skia, LibCore) that was born inside a hobby OS and still has clean platform abstractions: `LibWebView` separates chrome from engine and already has Qt, AppKit and Android frontends; processes (`WebContent`, `RequestServer`, `ImageDecoder`) talk over socket-based IPC; networking is through curl; rendering is Skia CPU raster by default. It exercises every layer we claim to have: the POSIX personality (threads, sockets, mmap, file I/O), the TCP/IP and TLS stack, fonts and text shaping, an image-raster path into the scene graph, a native UI frontend on the scene graph API, IME and clipboard. It cannot be faked with a framebuffer and a hardcoded page. It is also small enough (a few hundred thousand lines plus vcpkg dependencies) that a cross toolchain and personality can carry it, unlike Chromium.

## 3. Hard constraints

- **QEMU only** (`q35`, OVMF, KVM for speed, TCG for record/replay). Reference command line in `docs/06`. Nothing may require real hardware. Nothing may depend on QEMU specifics outside `board/qemu-q35` (see invariant I6).
- **Rust** for kernel and system, `#![no_std]`. C/C++ enters only through the personality and ported software.
- **Single address space, single privilege level** for AluminOS components. Hardware isolation (EPT) is reserved for future Linux guests; not in scope here.
- **Everything tested.** No change merges without tests that fail before and pass after. Integration tests run in QEMU with `isa-debug-exit` exit codes and serial logs.
- **No real-hardware drivers** beyond what QEMU emulates: NVMe, `qemu-xhci`, `igb`, `intel-hda`, virtio-*. They are written to the datasheet, not to QEMU behaviour (I9).

## 4. Architecture invariants (checked, not hoped)

Each invariant has an automated check in `cargo xtask arch-check` and a manual audit question in §6. Violations are either fixed or registered in `HACKS.md` with an expiry (§7).

| # | Invariant | Automated check |
|---|---|---|
| I1 | One address space; a "syscall" is a function call. No syscall instruction, no trap-based API, no ring-3 code in AluminOS components. | Lint: `syscall`/`sysret`/`iret`-based entry forbidden outside `arch::trap` (exceptions only). Benchmark: component→service call ≤ 20 ns. |
| I2 | Components are crates with typed interfaces; data crosses by ownership transfer, not serialization. | `cargo-deny`-style layer rules in `arch/layers.toml`; lint forbids `serde`/byte-protocol framing between native components; benchmark: file read and net receive hot paths have zero copies (counted by instrumentation in `debug` builds). |
| I3 | Every component is restartable: panic unwinds to its boundary, heap freed, state recovered. | Every component crate ships a `restart` integration test (kill mid-operation, assert system continues). CI fails if a component lacks one. |
| I4 | Device-class traits (block, net, input, display, audio) with ≥2 implementations; nothing above drivers knows which. | Conformance suite per trait runs against virtio and emulated-real devices. Layer rule: only `drivers/*` may depend on `virtio`/`pci`. |
| I5 | Distinct `PhysAddr`, `VirtAddr`, `DmaAddr`; DMA addresses only from the DMA mapper. | Newtypes with no `From` between them; lint forbids `as usize` casts on these types; grep-lint for raw pointer derefs outside `unsafe`-budgeted crates. |
| I6 | QEMU-isms (`isa-debug-exit`, `fw_cfg`, virtio-console, hardcoded addresses) exist only in `board/qemu-q35`. | Grep-lint for `0xf4`, `fw_cfg`, QEMU vendor IDs outside `board/`. Device discovery exclusively via MCFG/MADT/Limine. |
| I7 | UI is a server-side retained scene graph; apps write nodes; the renderer is a trait with CPU and (later) GPU implementations; apps never hand buffers over a protocol except as texture nodes. | Layer rule: no crate outside `ui/renderer` may touch framebuffers. Snapshot tests render the graph headless and compare images. |
| I8 | System services, not daemons-with-protocols: IME, clipboard, capture, shortcuts, session are components called directly. | Lint: no Unix-socket or message-bus server inside `ui/*` or `system/*`. If a design starts to look like Wayland, D-Bus, PipeWire or portals, stop and write an ADR. |
| I9 | Drivers are written to specifications. | Each driver crate's `SPEC.md` cites the spec sections implemented; register access goes through typed register structs; every doorbell/descriptor publish has an explicit fence; `volatile` accessors only. Lint: no plain pointer writes to MMIO ranges. |
| I10 | Linux/POSIX shapes live only in the personality. The kernel's native API has no `errno`, no fds, no `ioctl`. | Layer rule: `personality/*` depends on kernel crates, never the reverse. Lint: `errno`, `ioctl`, `fd` identifiers forbidden in `kernel/*`, `ui/*`, `system/*`. |
| I11 | `unsafe` is budgeted. | `unsafe_budget.toml` lists allowed `unsafe` counts per crate; CI fails on increase without an ADR. Non-driver crates are `#![forbid(unsafe_code)]`. |
| I12 | Hot-path performance is not worse than Linux in the same QEMU configuration. | Benchmarks vs. a Linux guest on identical QEMU settings: sequential read bandwidth, TCP receive throughput, input-to-frame latency, component call latency. Thresholds in `bench/thresholds.toml`. |

## 5. Milestones

Each milestone ends with: all acceptance tests green, an architecture audit (§6) with no open blocking findings, `HACKS.md` with no expired entries, and an ADR for every design decision made.

**M0 · Harness before kernel.** Repo layout, `cargo xtask` (build image, run QEMU, run tests, arch-check, bench, demo), `board/qemu-q35`, trivial kernel printing to serial and exiting via debug-exit. CI on a KVM-capable runner. `ARCHITECTURE.md` with I1–I12, `HACKS.md`, `adr/` with ADR-0001 (single address space) and ADR-0002 (component model).
*Accept:* `cargo xtask test` runs one passing and one deliberately failing integration test and reports them correctly; `arch-check` passes on the skeleton.

**M1 · Kernel core.** Limine protocol, HHDM, frame allocator, heap, uACPI (MADT, MCFG, FADT), SMP bring-up, per-core scheduler with P/E core-type table (all-P on QEMU), timers (TSC-deadline), component loader, component heaps + exchange heap, unwinding and restart, logging, deterministic test clock.
*Accept:* SMP stress test; component panic-and-restart test; 10k component calls benchmark ≤ 20 ns each; record/replay reproduces a seeded scheduler test.

**M2 · Devices and traits.** PCIe enumeration via ECAM, MSI-X, DMA mapper, virtio-blk/net/input/gpu(2D scanout), NVMe, `qemu-xhci` + USB HID (keyboard, mouse, and a `usb-host` passthrough test), `igb`, `intel-hda`.
*Accept:* trait conformance suites pass against both implementations of block (virtio-blk, NVMe), net (virtio-net, igb), input (virtio-input, USB HID), display (virtio-gpu, GOP framebuffer). Each driver has `SPEC.md`.

**M3 · Storage and network.** Own filesystem (crash-consistent, tested with fault injection) plus read/write FAT for interchange with the host; TCP/IP stack (own or an embedded `no_std` crate wrapped as a component); TLS 1.3 client; DNS; time sync.
*Accept:* fuzzed FS survives power-cut tests; `https` GET from the host over user-mode networking; throughput benchmark vs. Linux guest.

**M4 · Scene graph, renderer, shell.** Retained scene graph (rect, text run, image, texture, clip, transform, color space), CPU renderer (Vello-CPU-class) with damage tracking, per-output frame loop, input router with focus and hit-testing, system IME component with Latin and pinyin test engines, clipboard, shell with windows (move/resize/focus/decorations/launcher), a native terminal, text shaping with fallback (CJK test strings).
*Accept:* snapshot-image tests for every node type and for the shell; scripted-input tests (open, move, resize, type via IME, copy/paste); input-to-frame latency benchmark; IME test: typing `nihao` produces 你好 in the terminal.

**M5 · Personality and toolchain.** `x86_64-unknown-aluminos` clang target; mlibc sysdeps for AluminOS (threads, futex, mmap incl. W^X, epoll/eventfd, sockets and socketpair, files, time, signals via safepoints, `posix_spawn`-as-thread-domain, no fork); packaging of ported libraries: zlib, libpng, libjpeg-turbo, libwebp, freetype, harfbuzz, ICU, sqlite, openssl, curl, simdutf, Skia (CPU).
*Accept:* mlibc and each library's own test suite run inside QEMU with pass counts recorded and non-decreasing; a C program draws into a scene-graph texture node via the native API; zero-copy `mmap(file)` verified by the copy counter.

**M6 · Ladybird.** Cross-build Ladybird with vcpkg for the target; `WebContent`, `RequestServer`, `ImageDecoder` run as thread-domains with socketpair IPC; a `LibWebView` frontend written against the AluminOS scene graph API (tabs, URL bar, back/forward) with no Qt; Skia raster into a texture node; IME and clipboard wired.
*Accept:* the demo in §1. Ladybird's LibWeb text/layout/ref test suite runs in-guest with a recorded pass rate, which must not decrease. Kill-WebContent recovery test. Memory and startup benchmark recorded.

**M7 · Stretch (not required for the north star).** Venus Vulkan ICD in the guest (QEMU `virtio-gpu-gl`) behind the renderer trait, proving the GPU path before any real GPU; a second ported framework backend (SDL3 or winit) and a second native app.

## 6. Architecture audit cadence

Writing code and judging architecture are separate roles. An auditing agent that did not write the code runs:

- **Per milestone** (blocking): read `ARCHITECTURE.md`, the ADRs, and `HACKS.md`; sample 10 random non-trivial files plus every file touched more than 5 times since the last audit; answer the checklist below in `audits/<date>.md` with file:line evidence; file each finding as an issue tagged `arch`. Blocking findings stop the next milestone.
- **Every 25 merged changes** (non-blocking but tracked): the same checklist on the diff only.
- **Before any ADR is accepted**: a design review against I1–I12.

Audit checklist (answer each with evidence, not opinion):

1. Does any native component talk to another through bytes-on-a-pipe, a message bus, or a protocol version? (I2, I8)
2. Did any Linux shape leak into the kernel or UI layers: fds, errno, ioctl, `/proc`, signals as control flow, fork? (I10)
3. Is there a daemon? A thing that waits on a socket for requests from other components? (I8)
4. Could the renderer be swapped for a GPU implementation without touching apps or the scene graph? (I7)
5. Could `board/qemu-q35` be deleted and a `board/z790` added without touching any driver or anything above drivers? (I4, I6)
6. For each hot path (read, receive, present), how many copies, and why each? (I2, I12)
7. Which components lack a restart test, and what happens when they panic? (I3)
8. Where did `unsafe` grow and was each growth justified in an ADR? (I11)
9. Which `HACKS.md` entries are approaching expiry and what is the plan? (§7)
10. Which parts exist only to pass a test rather than to serve the design? Name them.
11. What would a Linux kernel developer recognise immediately as "the same thing again"? Is that a conscious choice recorded in an ADR, or drift?
12. What is the one structural change that, if not made now, will be unaffordable after the next milestone?

## 7. Hack ledger

Shortcuts are allowed; unrecorded shortcuts are not. `HACKS.md` has one entry per shortcut: what, why, which invariant it violates, the milestone by which it is removed. CI fails when an entry's expiry milestone is reached and the entry still exists. Deleting an entry requires the fix to be in the same change.

## 8. Agent operating rules

- Read `GOAL.md`, `ARCHITECTURE.md`, `HACKS.md`, and the latest audit before starting work.
- Red-green: write the failing test first, in QEMU where the behaviour lives.
- Prefer existing `no_std` crates and C libraries as *components behind traits* (uACPI, a TCP stack, Vello, Skia). Never prefer them where they would import a daemon-and-protocol design.
- When a design starts resembling Wayland, D-Bus, PipeWire, portals, or POSIX inside the kernel: stop, write an ADR explaining either why it is right here or what the AluminOS-native shape is.
- Performance claims are benchmarks in CI, never prose.
- Record every decision with a trade-off as an ADR; a decision without an ADR is a hack.
- Report status by milestone acceptance criteria only.
