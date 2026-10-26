# First display final review — 2026-10-26

Disposition: **approved for the scoped first retained-panel display tranche; no remaining blocker.** The final twenty-case matrix closes the runtime blocker in `2026-10-26-display-acceptance.md`. The narrow optional-argument launcher fix is approved. Exact unsafe ceilings from `2026-10-26-display-source.md` remain approved unchanged. This is 1024×768 actual scanout through owned 4 KiB mappings, not 4K-resolution or whole-desktop acceptance.

## Evidence independently inspected

Final retained roots, relative to `/home/crab/Projects/AluminOS-runs/` on each runner:

- Spark3 ARM/KVM: `run.AWOUBo4o/target/xtask/logs/run-1793021021002851286-2668128`; display case `aarch64-display-1793021164550536093-2668128`.
- Spark2 x86/TCG: `run.vhxM5zhf/target/xtask/logs/run-1793021182887062702-2087144`; display case `x86_64-display-1793021313476378521-2087144`.

Read the local copies under `target/remote-evidence/<runner>/<run>/logs/`, both session logs, final combined log `/tmp/aluminos-display-final2-matrix.log`, all twenty case results, display serial/QMP/check/command/provenance records, and source manifests. Both sessions contain ten final verified serial/case-specific verdicts and passing source-policy checks. The supplied aggregate command exit is 0; the retained per-target outcomes independently substantiate all twenty expected results, rather than relying on `host-result.txt` alone.

The original nine cases remain pass, deliberate fail, component-fatal, capacity, malformed-table, write-text, write-rodata, execute-data and retired-alias. ARM preserves exit 0 plus guest-shutdown for all nine, with the two deliberate failure cases classified `Ok(Fail)`. x86 preserves debug-exit 33 for expected Pass and 35 for expected Fail, without shutdown events. All have timeout false and no rejected lifecycle. The display case alone uses host cleanup.

Both final display results record exit 0, timeout false, exactly one `host-qmp-quit`, no rejected event, and screenshot-checked/quit-requested/quit-acknowledged all true. Raw QMP records contain screendump and its acknowledgement, then quit, host shutdown (`guest:false`) and quit acknowledgement. Both retained checks verify 1024×768 and seven exact RGB samples. Session logs also show successful post-build snapshot verification, ELF layout verification and display boot-state, takeover, filesystem and component verifiers.

Independently hashed both final PPM files and both first-capture PPM files: all equal `e4cdaa6210a8d89404408da29485c0187f1d08a2d93c9de0cb6f20f4dfea5559`. Decoded both first PNG/PPM pairs and confirmed pixel equality. Visually inspected the identical retained ARM PNG: dark background, blue-titled rear panel and green-titled front panel at the final offset/overlap. Thus the inspected pixels also describe both final captures; these are actual QMP scanout, not generated illustrations.

Read-only SSH inspection of both retained FAT kernel files confirmed ELF64 little-endian executables for the correct architectures, entry `0xffffffff80001000`, and agreement with each case's `image.sha256`:

- ARM: `2dd91f025b3ba1dd306694a6bdd45e604605ea5129cd3a6bab00d92fd8c1a4ad`.
- x86: `33c5627db3e50ce721dbedef6af0695d4f4000bd30ffd8d7a0421ee77de20806`.

## Source and runtime agreement

Compared current file bytes against both final source manifests: every existing recorded implementation/configuration file matches. Only documentation differed at inspection (`ROADMAP.md`, and the matrix audit in the x86 snapshot). Compared final manifests to first-capture manifests: implementation deltas are confined to `scripts/remote.sh`, `xtask/src/qmp.rs` and `xtask/test_remote_display.py`; draw, mapping, ownership and cache sources are unchanged.

Re-read the actual-root inspection/claim path, presentation implementations and desktop draw sequence. ARM inspects the post-switch roots before returning Active; x86 validates the post-switch state and inspects the actual CR3 tree before returning Active. Both issue a one-shot mutable owner borrow. The final serial records report ARM roots `[5a1f4000, 5a1f5000]`, 271 tables and 133722 leaves, and x86 root `1a02f000`, 270 tables and 134280 leaves, all with page-size 4096. ACPI reread, RAMFS and two balanced component recovery cycles precede display readiness in each boot. This corroborates the source inspection path; this review did not independently dump/reconstruct guest page tables.

ARM runtime reports WriteBack, pitch 4096 and RGB shifts [16, 8, 0]; x86 reports WriteCombining with the same pitch/shifts. The unchanged source completes ARM WB publication with bounded DC CVAC and DSB SY and x86 WC stores with SFENCE. ARM NC remains source-covered, not demonstrated by these runs. The unchanged scene retains the same Scene, Frame and second-panel NodeId across its update and two presentations. Final pixels establish the final state, not an observed animation or clipping stress case.

## Launcher and teardown

The final launcher correction uses `${5:-}` for the optional case check under `set -u`; `$5` is evaluated inside the branch only when a nonempty fifth argument exists. An omitted/empty argument therefore leaves the case array empty and runs the full suite, while validated explicit case forwarding is preserved. No verdict or lifecycle rule changes in this fix.

Read the actual-heredoc four-argument regression fixture and independently retrieved Spark2 `/tmp/aluminos-display-harness-isolated/remote-default-red.log` and `remote-default-green.log`: RED reproduces `bash: line 7: $5: unbound variable`; GREEN records both tests passing. No regression was rerun here. Current QMP source SHA-256 is `d9240515975a8a67b58e3cbdad99ed2f97fc82a4ae90c80563a875d40428a018`, exactly the already-approved guarded reset fix. Its prior approval is retained; final guests now also satisfy process/lifecycle acceptance. Earlier socket-reset and missing-fifth-argument runs remain failures, as recorded in the matrix audit.

## Exact unsafe approval and limits

The source-audit approval is inherited for byte-identical implementation and budget files, not enlarged or independently re-inventoried in this round:

| File | Exact approved ceiling |
| --- | ---: |
| `kernel/src/main.rs` | 19 |
| `arch/aarch64/memory.rs` | 10 |
| `arch/aarch64/display.rs` | 5 |
| `arch/x86_64/memory.rs` | 10 |
| `arch/x86_64/display.rs` | 3 |
| `arch/aarch64/transition.rs` | 1 |
| `arch/x86_64/transition.rs` | 4 |

New generic display, boot adapter, desktop and harness modules retain ceiling zero. Approval covers the exact previously reviewed sites/contracts, without spare capacity for future additions.

Explicitly excluded: concurrent `kernel/memory/src/frames.rs`, its tests, `toolchains/cxx` preparation and unrelated planning work. The inspected memory crate does not export the frames module; these additions are not evidence for, or approved by, this display acceptance. Subsequent implementation changes require their own review.

Acceptance is limited to retained panels and the CPU presentation path on the recorded ARM/KVM and x86/TCG environments. It does not establish input, interactive window policy, text/IME/clipboard, animation, performance, a complete desktop or Ladybird. Parent ADR/ROADMAP updates and a scoped tranche commit may describe this acceptance, not completion of the whole goal. This reviewer ran no tests, builds, VMs or agents, made no source edits or commits, and wrote only this audit.
