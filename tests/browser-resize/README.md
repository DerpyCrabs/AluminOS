# Genuine browser viewport resize

[ADR0086](../../adr/0086-browser-viewport-resize.md).

Focused checks ran only on Spark2, snapshot
`/home/crab/Projects/AluminOS-runs/browser-resize.ZmKHsdKX`, nightly2026-10-26,
max eight jobs. Seven native routing tests pass. The missing Resize variant is
recorded as the initial red. A fixed-width hit-test mutation fails with
`old fixed viewport retained`; restoring the source passes the focused test.
Five browser QMP/sequence/raster/clock tests and the real authenticated HTTPS page
fixture pass. Logs are retained in [evidence](evidence/).

```sh
CARGO_TARGET_DIR="$PWD/target/browser-input" CARGO_BUILD_JOBS=8 cargo +nightly-2026-10-26 test --offline --manifest-path tests/browser-input/Cargo.toml -j8
CARGO_BUILD_JOBS=8 cargo +nightly-2026-10-26 test --offline --locked -p xtask --test browser -j8
python3 tests/browser-page/test_fixture.py
./scripts/remote.sh test --target x86_64 --case browser --timeout 290
```

The actual guest shrinks the browser from 960×668 to 840×568 content pixels,
then restores it. A CSS-positioned badge colored by actual JavaScript viewport
dimensions distinguishes real engine reflow from native clipping. Existing HTTPS,
physical IME/clipboard, clock, memory and teardown checks remain required.
The complete command exited **0**, Spark2 `run.miRcGrHi`, invocation
`run-1793072612763673082-3648726`, guest
`x86_64-browser-1793072634220538614-3648726`. Actual build/layout, focused host and
policy checks, HTTPS, memory/ACPI evidence, all 46 input ACKs, six scanout barriers
and clean acknowledged QMP shutdown passed. Final clock duration was
**278.345302435 seconds**, within the unchanged 300-second budget; timeout and
clock-divergence bounds were not relaxed.

[Exact source/ELF/capture identities](evidence/identities.json). Every changed
runtime/harness source matches the immutable manifest. Original full evidence:
`target/remote-evidence/spark-2/run.miRcGrHi/`; the remote checkout retains the
complete source, frozen C++ inputs and actual kernel/image.

Parent visually inspected [real preedit](evidence/browser-preedit.png),
[resized viewport](evidence/browser-resized.png) and
[restored viewport](evidence/display.png). The actual resized capture has narrower
editors and a teal JavaScript badge at the new CSS-fixed position; restoration
returns the purple badge to its original position. Both fields retain café.
PNG files are viewing conversions; identities hash the original QMP PPMs.
The other three focus/baseline captures also passed their unchanged automated
content checks plus the original-size viewport badge check.

No local builds/tests/VMs, ARM target builds, subagents or commits were used.
This is implementation/parent verification evidence, not independent review.
General browser lifecycle, terminal/launcher, pinyin, cross-application clipboard
and performance remain open.
