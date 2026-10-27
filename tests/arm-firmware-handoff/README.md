# ARM firmware handoff and native input

The original `run.hnH7XB9v` failed with BusMasterEnabled; it remains a failure.
No PCI/DMA reset or admission implementation was relaxed. ARM now authenticates
its own v2 launch premise before reusing the existing owned idle reset path.

Firmware source, exact toolchain, CODE/pristine VARS, parsed FFS inventories and
binding guards are retained in `toolchains/firmware/arm/`. Its only source change
removes VirtioNetDxe from the ARM firmware volume. Modern transport still enables
BME/decode, but remaining consumers reject input/net subsystem IDs; no input
queues were initialized. Closed generated FAT/Limine, fresh VARS, no external
EFI media or firmware input intervention and immutable topology are mandatory.

Exact Ubuntu ARM QEMU source evidence in `toolchains/firmware/arm/qemu-evidence/`
traces synchronous boot block reset and PCI_CFG byte dispatch. RAMFB requests an
external legacy x86 VGA ROM: `-L` adds a path, retaining defaults. The final
harness freezes/pins that actual ROM in the first directory and changes CWD to
the fresh run directory, without a same-name relative file. The exact ROM has no
EFI/PCIR image, so ARM firmware cannot execute an input/network option ROM from
it. A later network launch additionally requires explicit empty NIC `romfile`.
The v2 contract grants input only; it cannot mint the separate network proof.

## Actual results, Spark3 KVM, maximum eight build jobs

- `run.SEvfiz4w`: **failed before guest boot**, VARS inherited source snapshot's
  read-only mode. Corrected by making only the disposable per-run copy writable.
- `run.7cvt5glC`: display **passed** with real capture and owned reset/buffer
  checks. This preceded the final ROM pin and is not the complete closed launch.
- `run.UZznj5XV`: **failed after successful ARM input compilation**, remaining
  x86-only QMP gate rejected the run. No guest interaction claim for this attempt.
- `run.MJXwG8xU`: `scripts/remote.sh run --target aarch64 --case input` exits **0**
  with the final firmware/ROM contract. Invocation `run-1793088102677148621-2157376`,
  guest `aarch64-input-1793088116032714386-2157376`. Two native devices and four
  DMA queues, 13 acknowledged physical QMP inputs, exact `ab`/drag/resize result,
  full baseline/final raster checks and clean acknowledged QMP quit. Parent
  inspected actual captures: window moves to (568,320), resizes to 300×220, with
  pointer at (620,335). This is native input, not browser/IME acceptance.

Eight launch contract tests and two input evidence tests pass remotely against
the corrected source. The guest wrapper explicitly skips unrelated host suites.
Per-run commands, serial, QMP, hashes, captures and verdicts are in `evidence/`;
complete immutable source/ELF/logs remain in the named Spark3 run directories and
`target/remote-evidence/spark-3/`. No x86 guest was rerun or original work replaced.

Next: separately authenticated ARM network launch, real entropy/time, genuine
C++/TLS/thread startup, browser rendering, Google search and Speedometer.
