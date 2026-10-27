# Goal completion inventory — 2026-10-27

Parent read-only source/evidence review, followed by documentation corrections.
This is **not** the independent milestone audit required by GOAL §6. No builds,
tests, guests, benchmarks or agents were run for this inventory. No acceptance
criteria, milestone, unsafe budget or hack expiry was changed.

## What is actually verified

The latest complete command is:

```sh
./scripts/remote.sh test --target x86_64 --case browser --timeout 290
```

Spark2 `run.G8u7N7Hl`, invocation `run-1793070121873249279-3195701`, exited zero.
[Exact evidence and limitations](../tests/virtual-reuse/README.md) include the
source comparison, actual ELF identity, 16 real guarded reservation-reuse cycles,
HTTPS, 38 acknowledged physical inputs, five scanout barriers and clean teardown.
The earlier run and every failed derivative remain distinct. This inventory
reuses those results; it does not rerun or independently certify them.

Current instructions suspend ARM implementation/testing. Historical ARM results
remain historical; x86 evidence cannot complete the original both-target goal.

## Original demo acceptance versus current behavior

| GOAL §1 requirement | Current evidence | Remaining work |
| --- | --- | --- |
| One `cargo xtask demo` command | The explicit remote browser command above builds and verifies the finite demo | `xtask/src/main.rs` accepts build/test/host-test/arch-check, not demo; command naming is separate from behavior |
| Boot under 5 seconds with KVM | Current authorized x86 target is q35/TCG; end-to-end fixture has a bounded 300-second clock window | No boot-speed measurement or KVM performance claim; the clock budget is not a boot benchmark |
| Terminal and info windows, move/resize/focus/decorations | `ui/desktop/src/lib.rs` provides decorated windows, focus, retained contents and title dragging | No native terminal, launcher or window resize API |
| Launch Ladybird in a third window; HTTPS images/CSS/JS | Genuine engine starts directly, fetches authenticated HTML, renders CSS, executes DOM checks and displays text controls | User-driven launcher, image-loading fixture and general browser chrome/navigation coverage |
| URL-bar IME, Latin+pinyin; terminal↔browser clipboard | Real system dead-acute preedit, café commit and clipboard between two browser textareas | URL bar, pinyin engine and cross-application transfers; textarea proof does not imply these |
| Complete test/conformance/snapshot/benchmark suite | Focused browser command and historical finite suites pass within recorded scopes | No current whole-suite or benchmark acceptance; second-driver conformance absent |
| Kill/reload WebContent; terminal survives/restarts | Filesystem owned-panic recovery is independently accepted | `browser_guest.rs::run` explicitly quarantines on Exit and does not restart; terminal is absent |

The later native typed-call/owned-queue direction supersedes the historical M6
socketpair-IPC implementation suggestion. Do not introduce serialized native
IPC to satisfy that older wording.

## Architecture and milestone gaps

- **I1/I2/I12:** direct calls and ownership exist, but no call-latency, copy-count,
  receive/read/present throughput or identical-Linux comparison suite is present.
  Font allocator measurements are a scoped optimization, not that suite.
- **I3/M1:** the filesystem restart proof does not cover browser/driver/service
  lifecycles. Browser activation uses immortal state and one-shot slots; terminal
  Exit retains owners. General component ownership, quiescence and reload need
  implementation before destructive kill tests can claim recovery.
- **I4/M2:** one native virtio implementation for input/net and boot framebuffer
  presentation do not satisfy two implementations per device class. Block/audio
  drivers and their conformance suites are absent. PCI and DMA smoke alone are
  not device-class completion.
- **I5:** the new retired-VA reuse rule has measured x86 proof and parent source
  review, but independent review is pending. Finite peak table/manifest capacity
  and fragment retention remain explicit. No limit increase or weakened guard
  semantics is inferred from the passing browser.
- **I6/I9:** per-driver normative reasoning exists in ADRs, but only
  `drivers/serial/SPEC.md` is present under `drivers/`. Driver-specific SPEC
  coverage and whole-tree platform/fence review remain required.
- **I7/I8/M4:** retained images, CPU rendering and system Interaction are real.
  Window resize, launcher, terminal, pinyin, broader shaping, session services
  and cross-application acceptance remain separate capabilities.
- **I10:** `kernel/Cargo.toml` explicitly depends on personality runtimes and
  `arch/layers.toml` permits it. `personality/libc/runtime/src/native.rs` defines
  the typed contract implemented by `kernel/src/personality_backend.rs`. The
  contract contains no native POSIX fd/errno dispatch, but this still reverses
  the original crate direction. Reusable memory/platform/scheduler cores remain
  inward-facing; the image composition/adapters do not yet have a separately
  enforced boundary. ARCHITECTURE.md's contrary blanket assertion was corrected.
- **I11:** current policy passes only its declared lexical checks/allowlists.
  It does not prove I10, complete C/C++ safety or independent review of every
  latest change. Existing bootstrap hacks are retired; no new waiver is implied.
- **M1/M3/M5/M6:** SMP, persistent filesystem/power-cut testing, general DNS/time
  service, upstream library in-guest suites, full LibWeb test coverage and
  browser recovery remain open. RAM storage and fixed reviewed host routing
  cannot stand in for those requirements.

## Next bounded work

The current x86 browser demo is usable acceptance evidence, not a reason to
rebuild it for documentation edits. The next structural task should separate
native service contracts and image composition from personality implementation:
move the typed contract to a native-owned crate with a compatibility re-export,
keep concrete native implementation inward-facing, and explicitly model the
final image's adapter wiring. Inspect all current implementors and frozen ABI
fixtures before making that change; changing paths/allowlists alone cannot
satisfy the dependency rule. This is a proposed next implementation, not work
performed by this inventory.

In parallel in the roadmap (not delegated here), shell/terminal/pinyin and
browser lifecycle remain visible product requirements. General browser restart
must first establish full child/callback/TCB/TLS/VM/DMA quiescence; do not add an
unsafe reset of the current one-shot globals merely to produce a green marker.
