# Incremental build and runner checks

The normal process uses `~/Projects/AluminOS-build` on each runner. Source sync
uses rsync deletion while protecting `target/`; Cargo shares its target directory
across checks. Native archive validation remains, but identical files and metadata
are reused with unchanged timestamps. Shell/derp C++ compilation uses ccache
with compiler-content validation. There is no alternate clean/isolated mode.

Only the current invocation's result logs are downloaded. Firmware, emulators,
ROMs, native archives and compiled images stay on the runner. Source manifests
record the live checkout; the run's `source/` link is not an immutable archive.
Guest boot media, writable firmware variables and test disks remain per-run.

## November 1 measurements

Raw successful and failed runs, commands, linker reproducers and the experimental
Wild patch are retained under ignored `artifacts/build-performance/`; runner logs
are under `target/remote-evidence/`. These are single end-to-end samples, not a
statistical throughput claim. First-run costs and repeat-run costs are distinct.

| Work | Before / first run | Reused run |
| --- | ---: | ---: |
| ARM pass: sync, build, VM and results | 45.59 s, original wrapper | 8.42 s, final repeat |
| Kernel Cargo step in that ARM check | 11.09 s | 0.05 s |
| x86 pass: sync and build on Spark2 | 42.32 s, empty new cache | 2.95 s |
| Four real shell C++ objects on Spark2 | 7.56 s, ccache miss | 0.070 s, four direct hits |

The final ARM pass/fail/pass sequence took 9.31/11.76/8.42 s; all three
matched their expected guest outcomes. The complete native host suite on mind
passed in 156.74 s, including Rust, Python and architecture checks. Generated
Rust fixture suites now share `target/host-fixtures` for dependency reuse.

The ARM browser candidate `osruntime09@4d63447ff6a2c3dc9593784435e826f02854ad6ebf4a7fd4eb3c096bead19a90`
built in 23.76 s with an empty native-input cache. Reusing it and running the
actual browser guest passed in 11.37 s. These two times include different work
(build-only versus boot/check), so they are not a before/after speedup ratio.
The historical default ARM activation inputs reject the current runtime header;
that failure is retained as `browser-arm-cold.log`, not counted as a successful run.

The newly built x86 block image also passed the existing authenticated mind/KVM
runner: exit 33, whole disk verified, exactly sector 17 changed, process reaped.
The source/build and KVM packaging are the existing `kvm_block.py` contracts.
General `xtask run/test` is still the Spark guest launcher; sending it directly
to mind does not substitute the native KVM harness. Native mind host tests use
the same pinned Rust toolchain as the Sparks.

## VM follow-up

Normal launches now set `-boot menu=on,splash-time=0` in both xtask and the
shared native x86 adapter. EDK2's `menu=off` retains the platform default wait;
explicit zero splash time removes it without replacing firmware or skipping boot.
The QMP loop waits for socket readiness instead of sleeping after every exchange.
It retains the 10 ms bound for serial-file checks and guest deadlines.

Three real ARM boots per option, same built image and pristine VARS each time:

| QEMU option | Median process lifetime | Guest result |
| --- | ---: | --- |
| Previous default | 5.410 s | 3/3 pass |
| `menu=off` | 5.498 s | 3/3 pass |
| `menu=on,splash-time=0` | 0.538 s | 3/3 pass |

The subsequent complete remote pass/fail/pass sequence took 5.37/3.36/3.44 s;
the first includes recompiling xtask. The 3.44 s repeat supersedes the 8.42 s
result above. ARM display, physical input and browser checks also passed; browser
sync/build/boot/check took 5.67 s. Native x86 block/KVM passed with exit 33,
whole-disk verification and owned process cleanup. The complete xtask Rust suite
and native x86 adapter/block Python tests passed.

Each invocation and guest directory now contains `timings.json`. One final ARM
pass measured inputs 1.011 s, build/layout/source verification 1.112 s, VM
preparation 0.185 s, guest 0.456 s, result verification 0.100 s. Outer SSH/rsync
and Cargo-launch time are outside these nested phase records. These are samples,
not percentile or load-testing claims.

Investigated remaining manifest hashing (11,730 files, 1.135 GB). Three samples
per option: 1/2/4/8 worker medians 0.626/0.598/0.597/0.755 s; single-worker
read/stream/mmap-large medians 0.634/0.622/0.584 s. All reproduced the same
manifest. Kept the simple implementation: the small gain does not justify a
parallel or mmap path. That experiment added no digest cache; the subsequent incremental-manifest policy is described below.

The current VM owner is Rust; Python result checks account for only about 0.1 s.
No Bun wrapper or second test runner was introduced. A future typed scenario API
should own guest events and test lifecycle, rather than wrap the existing
scripts in another process. Reusing a running guest across independent scenarios
requires a guest command/reset protocol; current feature-selected kernel cases
and expected fatal exits still need their actual boots.

Raw variant commands, serial chunks with monotonic receive times, all successful
and unsuccessful probes, host-test logs and native results are retained in
ignored `artifacts/vm-performance/`; normal run evidence stays under
`target/remote-evidence/`. Probe scripts there reproduce the exploratory runs
against their retained runner inputs. The normal reproduction commands below
exercise the optimized path directly.

## Incremental manifests and agent diagnostics

The next optimization replaces repeated full-tree hashing with a runner-local
`target/xtask/source-digests.json` cache. Every scan still enumerates all retained
files and rejects special files/links. A digest is reused only when device, inode,
size, nanosecond mtime, nanosecond ctime and mode match. Changed files are hashed
with before/after identity checks; additions, removals and edits are reported by
name. A checksum detects damaged cache contents; invalid caches are rebuilt.
This is a local filesystem build cache, not independent tamper attestation.
Firmware/native input pin checks remain separate. The source manifest records
its reuse policy explicitly.

A warm scan of 11,733 files took 0.054 s. Complete repeat ARM pass took 1.57–1.94 s
(previous 3.44 s), and repeat x86 build-only took 0.91 s (previous 2.95 s).
The first runs after synchronization/cache or compiler changes were 2.40 s and
3.06 s respectively; they are retained, not included as warm results. ARM browser
passed in 3.58 s. These are individual samples, with raw data and failures under
ignored `artifacts/agent-performance/`.

Every remote invocation now generates:

- `summary.json` and `summary.md`: command status, full validation outcome, phase
  timings, bounded error/serial/QMP excerpts and links to full evidence and remote
  build artifacts. Reports link the preceding report and compare source hashes
  when the preceding command matches.
- `target/remote-evidence/<runner>/latest.json`: stable entry point for agents.
- `outcome.json` per guest: written after all validators, including on error.
  Intermediate `result.txt` or guest `TEST PASS` cannot override a later failure.
- `serial-events.jsonl`: incrementally captured lines with host receipt times;
  these are observation times, not precise timestamps from the guest clock.
- `failure-state.json`: on timeout/QMP error, the pending command, protocol stage,
  elapsed time and owned process status/stat/wchan/schedstat before termination.

Expected guest FAIL remains a successful negative test when all checks pass.
Diagnostic/visual acceptance notes remain explicit even when the harness succeeds.
Full raw logs remain available when excerpts are truncated. Runner-only source
symlinks are no longer downloaded as dangling local links. Host Rust panics retain
backtraces. Agent instructions in the root `AGENTS.md` describe using saved
reports before scheduling another VM run.

Validation includes cache reuse without rereading unchanged files, restored-mtime
edits, atomic replacement, additions/removals, damaged caches, symlink rejection,
changes during hashing, late-validator failure after guest PASS, expected negative results and incomplete
reports. A real browser run deliberately limited to one second failed as expected:
its final outcome, timeout state and serial timeline were retained and inspected
offline. The subsequent unrestricted browser run passed. The complete xtask suite
passed, including mock QMP lifecycle, timeout, input, text and browser scenarios.
The mind host suites also passed after correcting the negative display fixture's
assumption that an unexpected guest shutdown must produce EOF rather than a
socket reset. The final architecture gate identified missing zero-unsafe entries
for the two new Rust modules; these were registered and the gate then passed
locally and on mind. Failed complete invocations and the successful targeted
checks remain in the artifact archive.

## Linker evaluation

- Installed mold 3.0.0 and built mold main
  `331ac663668dc0b1f4949403854613b9b1913025` both reject `ENTRY` in our script.
  Main still lacks the `SECTIONS`/`PHDRS` layout implementation. Replacing those
  with flags would not preserve the kernel's exact memory/permission/TLS layout.
- Built Wild `640b1a890e23ce41371704942a7a811f176a870f`. An experimental parser
  extension routes `SORT_BY_INIT_PRIORITY` through its existing initializer-order
  machinery. Real x86 inputs then fail on empty TLS section layout; real ARM
  browser inputs fail with references to discarded COMDAT sections. The patch
  is retained in the artifact archive and is not used by normal builds.
- Replayed the exact browser link on Spark3 with the current Rust LLD. Median of
  three runs: default 0.299 s; 1/2/4/8 threads 0.396/0.339/0.315/0.303 s.
  Kept the existing linker and thread policy: no measured gain from changing them.

VM snapshots restore the old kernel and device state, not a newly built OS.
The current loaders/tests need firmware handoff and initialized devices. We kept
real boots and KVM, without adding a second reset/snapshot/kexec execution path.
Direct Spark2-to-mind SSH is not configured (alias resolution and host-key checks
failed); no credentials or remote SSH configuration were changed.

## VM input reuse, validators and batched probes

Follow-up samples and failed attempts are retained under
`artifacts/harness-options/`; real run reports remain in `target/remote-evidence/`.
The first sample per image includes recompilation and is reported separately in
`cases.json`. Warm comparisons use rounds 1 and 2, not the initial builds.

| Experiment | Previous work | Normal process now |
| --- | ---: | ---: |
| Four ARM post-activation memory checks, complete remote cycles | 4.92 s total | 1.17 s, one boot |
| Eight Python validators on one real ARM pass transcript, median of five | 146 ms | 31 ms |
| x86 QEMU/CODE/VARS immutable preparation on Spark2, median of five warm samples | 71 ms | 0.20 ms |
| x86 ROM preparation on Spark2, median of five warm samples | 58 ms | 5.27 ms |

The normal suite automatically groups write-text, write-rodata, execute-data and
retired-alias probes in `memory-post`; all four still produce independently checked
fault/restoration records. Each case can execute only once. Root/table and exception
state checks still run for each probe. Capacity/malformed-table rejection tests
remain separate boots because they exercise pre-activation failure. The case set
is unchanged: 16 logical cases use 13 images before architecture-specific skips.
Focused case selection remains available for diagnosis; there is no fast-mode flag.
The group passed on ARM/KVM and x86/TCG. Negative parser tests reject missing,
duplicate, reordered and non-restored probes; feature tests reject mixed selections.

Pinned QEMU, CODE and pristine VARS templates share `target/xtask/vm-inputs/`.
Source and cached metadata identities must match the verified receipt; changes
trigger SHA256 validation and repair, while changed source pins fail closed.
Closed x86 ROM trees also retain their pinned manifest and detect added/deleted or
changed files. Writable VARS and disks are still fresh for each boot.
`xtask/verify_guest.py` reads serial once and runs the existing validators in one
process. `validation.json` records every check, timing and error, including other
checks after a failure. Final acceptance still requires all selected checks.

Warm ARM pass cycles were 1.32/1.43 s; the browser candidate above took 3.70/3.48 s.
The latter does not show a gain over the preceding 3.58 s sample. These changes
reduce harness work, not browser execution time.

The existing authenticated mind/KVM block harness was profiled and exercised in
four alternating pairs with ordinary versus event-driven pidfd process waiting.
Every run verified debug-exit 33, all disk bytes and process cleanup. Ordinary
samples were 2.55–2.82 s and pidfd samples 2.50–2.84 s; no stable end-to-end gain.
The 2.807 s profile attributed 2.511 s to waiting, 0.109 s to bundle validation and
about 0.028 s to imports. Raw native runs remain on mind in `AluminOS-build/target/kvm-wait-*`; the profile
and timing JSON are also archived locally. The pidfd prototype was not adopted. A full Rust/Bun
rewrite or merger of native and Spark launch contracts was not implemented:
profiling does not establish a speed benefit, and native preflight/topology checks
must not disappear. This is a measured decision to retain the working native
adapter, not a claim that a rewritten harness was benchmarked.

## Reproduction

```sh
python3 -m unittest discover -s tests/build-pipeline
python3 xtask/test_snapshot.py
python3 xtask/test_remote_display.py
python3 toolchains/cxx/x86-context/test_package.py
cargo +nightly-2026-10-26 test --locked -p xtask
./scripts/remote.sh run --target aarch64 --case pass
./scripts/remote.sh run --target aarch64 --case fail
./scripts/remote.sh run --target aarch64 --case pass
./scripts/remote.sh build --target x86_64 --case block
./scripts/remote.sh host-test --target x86_64
```

Transport tests exercise real local rsync: unchanged mtimes, deletion propagation,
cache preservation and current-run-only retrieval. Native-input regressions cover
reuse, cache corruption repair, source hash rejection, changed approved inputs,
asset deletion and symlink rejection. The pass/fail/pass sequence exercises
feature changes against shared Cargo outputs with real guest result checks.

Runner prerequisites include ccache (installed on Spark1/2/3 during this work)
and standard rustup nightly-2026-10-26 (installed on mind; its existing Cargo
download cache is retained).
C++ command records now include the cache launcher. No services or running
interactive desktops were restarted; no historical run directories were deleted.
