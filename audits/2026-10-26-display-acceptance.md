# First display acceptance review — 2026-10-26

Disposition: **narrow QMP reset fix approved; retained first-panel scanout demonstrated on both architectures; final harness/matrix acceptance pending.** No source blocker found in this final fix. The existing display source audit remains the source/unsafe-budget review.

## Exact final patch

Compared current `xtask/src/qmp.rs` directly with the retained Spark3 source at `/home/crab/Projects/AluminOS-runs/run.v8AsE70k/target/xtask/logs/run-1793020593613746580-2588984/source/xtask/src/qmp.rs`. Retained SHA-256: `4a14d44d55874c3678f401697e60cfcb799c7876f56bb0a857ada35ffc2f20ca`; reviewed current SHA-256: `d9240515975a8a67b58e3cbdad99ed2f97fc82a4ae90c80563a875d40428a018`.

The delta is confined to stream signatures generalized to `Read + Write`, their import adjustment, the guarded ConnectionReset branch, and its deterministic regression test. Reset is tolerated only for display after screenshot checking and requested/acknowledged quit, with neither pending command nor buffered partial JSON. It returns from the pump, not from process acceptance. `run_inner` still waits/reaps the child, drains at exit, and enforces its timeout. The display classifier is byte-identical to retained source (SHA-256 `22acb2b67c263022054a875f8a91c93f984680d2a2888e2c8ced20ab2ea2756c`): exit 0, exact serial markers, exact host-qmp-quit lifecycle, no rejected event, checked capture and acknowledged quit remain required. Normal-case reset handling remains an error.

Read the deterministic test: it supplies raw OS error 104 after complete protocol records, accepts the acknowledged display case including the second exit drain, rejects missing acknowledgement, partial JSON and non-display cases, and checks that nonzero exit/timeout remain failures. Parent reports RED before the fix and four focused checks GREEN on Spark2; this review did not rerun or independently retrieve those test execution logs.

## Retained first-guest evidence

Inspected these local evidence directories (under `target/remote-evidence/`):

- `spark-3/run.v8AsE70k/logs/run-1793020593613746580-2588984/aarch64-display-1793020603903509650-2588984`
- `spark-2/run.endoyEyy/logs/run-1793020622202635584-1982549/x86_64-display-1793020632516897830-1982549`

Both serial logs record owned roots with 4096-byte pages, successful post-takeover ACPI reread, RAM filesystem operations, two caught component-recovery cycles with balanced heap and restart, then the exact display-ready and PASS markers. ARM reports WriteBack and x86 reports WriteCombining, each with pitch 4096 and RGB shifts [16, 8, 0]. These runs demonstrate ARM WB, not an ARM NC runtime case. Actual-root inspection implementation and ownership/cache contracts are covered by the preceding source audit; no new whole-tree reconstruction from ELF was performed here.

Both QMP logs contain a real screendump command and matching acknowledgement, followed by requested quit, `SHUTDOWN` with `guest:false` and `reason:host-qmp-quit`, and matching quit acknowledgement. Both stored display-check logs report 1024×768 and seven exact RGB samples verified. Independently decoded retained PPM/PNG pairs: pixels match within each pair, and both architectures' PPM files share SHA-256 `e4cdaa6210a8d89404408da29485c0187f1d08a2d93c9de0cb6f20f4dfea5559`. Visually inspected the matching image: two overlapping retained panels on a dark background, with blue/green title regions and the expected final placement. This is 1024×768 scanout using 4 KiB mappings, not 4K-resolution display evidence.

Both original `result.txt` files still report `QMP/process error: Connection reset by peer (os error 104)`. Those runs remain harness failures; successful pixels and quit acknowledgement do not retroactively establish a successful process exit. The run-level `host-result.txt` reporting `Ok(())` is not sufficient guest acceptance evidence.

## Outstanding acceptance

At review time `/tmp/aluminos-display-final-matrix.log` contains two failed launch attempts (`run.GTdN74h7` on Spark3 and `run.vd3QdKR4` on Spark2), each ending `bash: line 7: $5: unbound variable`. No completed final 20-guest matrix was supplied in this round. Require final paths and complete runner/verifier outcomes for nine normal cases plus display on each architecture before closing runtime acceptance of the shared-memory changes and reset fix.

Approval is limited to the first retained-panel display interface and the narrow source fix. It does not establish interactive window management, input, animation, performance, clipping stress, a complete desktop, or Ladybird. No tests, builds, guests, subagents, source edits or commits were run by this reviewer. Only this audit was written.
