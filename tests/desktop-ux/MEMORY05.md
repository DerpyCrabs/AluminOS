# Memory05: staged matched runtime/allocator experiment

Status: composition/admission only. No Memory05 image or guest has been built
or launched. The parent's separate uninstrumented runtime20 gate is released;
parent source/candidate/plan review is still required before guest execution. Memory04's
eager OOM and reserve Loading-editor stall remain failed/unqualified; this new
experiment neither reruns nor relabels them.

Both explicit candidates are in Spark1's owned store
`/home/crab/Projects/AluminOS-perf-20261031-t3-e47bbcd0/target/memory05-inputs01`:

- Eager: `contextinitialized-runtime01@cb26a4377a1fe6315e9c70902d36140ffdf5c9586cc6da1e8184a7d66a393411`.
- Reserve: `contextinitialized-reserve01@099cbabbc7f07d0a96641cfd5b506f145782b5bfb10b32cddfdb362ca2bf2f5d`.

The eager input is a read-only copy of the parent's Spark2
`AluminOS-presentation-handoff-20261031/target/gc-runtime-store01` candidate.
Its initialized JS callers and presentation changes are inherited intact;
the original collector remains uninstrumented. Its entire libc equals d931
(`0af526d99a3e02f3c734ee4f90c278b325d12c54afbd5e8e3563796b5b5d6839`).
The reserve recipe authenticates d931 and a809, then replaces only libc
occurrences 421/422 (`rpmalloc-rpmalloc.o`, `rpmalloc-native.o`). All 426 member
names/order, 424 other member payloads and 77 other cb26 runtime leaves remain
identical. Only the archive symbol index is rebuilt with pinned LLVM ar.
Descriptors remain unaccepted and defaults unchanged.

Raw proof/commands: `target/memory05-composition01/` and the derivative's
`reserve-runtime-composition.json`. Standard freezer receipts for both inputs:
`target/memory05-freeze01/`. Five composition controls pass in
`target/memory05-compose-controls01.log`; four affected ARM admission/forwarding
executions and the new Rust pair-admission control pass in
`target/memory05-{arm,xtask}-candidate01.log`. The unchanged d931/a809 default
contract also passes in `target/memory05-xtask-default02.log`; the earlier
zero-test filter receipt is retained as `default01`. No shared `main.rs` edit
is needed.

## Prospective workflow

The review source snapshot and complete argv/pin/fixture plan are retained in
`target/memory05-source01/` and `target/memory05-stage01/plan.json` on Spark1.
Before each future build, verify the working checkout against that immutable
manifest; both actual xtask build snapshots must match it. A changed source
requires a newly reviewed plan, not an update to an in-flight comparison.

Freeze one reviewed source snapshot, helper set and shell assets for both arms;
record its commit, full manifest and exact image/closure/tool/firmware/QEMU/slirp
hashes before collection. Build both with the existing ARM helper, two jobs,
legacy idle, one KVM vCPU, 8192MiB and the same native capacities. The only
runtime difference must remain the proved two libc members. Do not substitute
the old d931/a809 images, diagnostic collector or a different C++ candidate.

Use a fresh clone of the same recorded normal backend/frontend and fixture
recipe for each arm, in fixed eager/reserve order. Preserve original payloads,
normal v6 audio, input pacing and all existing per-run TLS/nonce/clock/VARS
policies. Shared data must be byte-identical before launch; edited fixture
state cannot carry into the next arm. Existing personal services stay running.

Require actual 1920×1080 initial extent and the strict current painted-shell
overlay/raster gate before the first launcher input. Initial extent is not a
mode generation. Keep the existing real Page/native-extent and changed-mode
fresh-tail checks; no dimension-only fallback or input retries.

Run the complete default workflow without `--stages`: initial Library, second
Library, Source browsing, geometry/focus, PNG open/rotate/original/retire/reopen,
text open/edit/save, full audio waveform attempt, clipboard copy/move, ordinary
HTTPS browser, independent Google and ordered cleanup. Every selected stage
must pass; blocked/skipped/unsupported stages are failures, even if later
independent stages continue. Preserve exact changed host bytes and target-view
pixels/ACK/HTTP proof. An OOM, guest fatal or indefinitely Loading editor cannot
qualify. No RAM increase, threshold adjustment or selective replacement run.

Retain serial/QMP/HTTP, all captures/WAV, process/vCPU/RSS samples and sampler
cost, live-view/lifecycle receipts, full plans/commands and failed attempts.
On failure, use only the existing owned Session peer's bounded diagnostic
before teardown; a diagnostic error is retained, never repaired by a second
QMP client. Reap only owned processes and preserve their cleanup receipts.

This legacy-idle memory experiment does not qualify default activity idle,
first-glyph latency, extended media controls/video, persistence or Linux-relative
performance. The remaining idle/default gates are audited in
[IDLE-IMPLEMENTATION.md](../desktop-media/IDLE-IMPLEMENTATION.md#remaining-default-admission-gates).
