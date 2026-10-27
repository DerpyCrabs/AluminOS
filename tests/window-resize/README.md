# Native window resize evidence

Decision: [ADR0085](../../adr/0085-native-window-resize.md).

Focused host checks ran on isolated Spark2
`/home/crab/Projects/AluminOS-runs/window-resize.Tq0vZYGH`, nightly2026-10-26,
max eight jobs. The original red log reports missing resize/bounds APIs. Final
checks cover four resize tests, four real input-guest state tests, the four
existing desktop content/window tests, two QMP/classifier tests and source policy.
The QMP test includes a synthetic unresized final frame that must fail.

```sh
cargo +nightly-2026-10-26 test --offline --locked -p aluminos-desktop -j8
cargo +nightly-2026-10-26 test --offline --locked -p xtask --test input -j8
cargo +nightly-2026-10-26 xtask arch-check --target x86_64
```

Guest command:

```sh
./scripts/remote.sh test --target x86_64 --case input --timeout 180
```

The gesture comes through genuine QMP input devices, the native virtio driver and
Desktop. No guest geometry setter, injected native event or fabricated scanout is
used for acceptance. Final outer bounds must be `(568,320,300,220)` and the full
RGB image must match the independent host oracle, including newly exposed areas.
The complete command exited **0**, Spark2 checkout `run.CQD9XpWQ`, invocation
`run-1793071938880589803-3528572`, guest
`x86_64-input-1793071952226469855-3528572`. Host tests, build/layout, existing
boot/tree/ACPI/runtime checks and actual input/full-raster checks passed. QMP
acknowledged all 13 commands and host quit; QEMU exited zero without timeout.

[Exact identities](evidence/identities.json) match every changed source to the
immutable guest manifest. Kernel SHA256:
`5a2135aa880791d87b08fc3367fee5456e2c1c8c34ae3ecca8553ce8edbcd971`.
Original evidence is retained under
`target/remote-evidence/spark-2/run.CQD9XpWQ/` and in the remote checkout.

Both actual captures were visually inspected: [baseline](evidence/input-baseline.png)
and [dragged/resized result](evidence/display.png). PNGs are viewing conversions;
the manifest records original PPM hashes. The top window shrinks from 420×300 to
300×220, keeping the visible corner handle, with the old extent correctly exposed.
The final keyboard/cursor evidence remains present.

No local builds/tests/VMs, ARM target builds, commits or subagents were used.
This is parent implementation/verification evidence; independent review remains
pending. The browser's fixed viewport is not opted into resizing yet.
