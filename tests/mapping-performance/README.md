# General native memory subsystem measurements

The purpose is a sound, efficient memory subsystem for all callers. Linux and
Speedometer 2.0 are reference workloads, not targets for special-case behavior.
All execution is on Spark3 ARM/KVM, 1 vCPU/8GiB, pinned toolchains. No browser,
JavaScript, resource, clock or workload substitution. Raw failures are retained.

## Implemented changes

ADR0098 first removed redundant mapping work. ADR0099 then introduced an explicit
exclusive page-table owner: full admission once, checked affected paths/writes,
new-table initialization before publication, readback and quarantine on failure.
Generic defensive APIs and x86 remain intact. Full audits remain available.
CPU immutable identity is retained while mutable controls are read freshly;
allocation no longer zeroes backing twice. Small-range global all-level TLBI
preserves ordering and retirement; its isolated performance benefit is uncertain.
These changes exploit actual ownership, not a VM detection or benchmark path.

Median allocate/materialize/release with 511 background owners:

| Size | Original | Incremental + capabilities | Linux separated |
|---|---:|---:|---:|
| 4 KiB | 3.941 ms | 11.344 µs | 4.528 µs |
| 64 KiB | 3.965 ms | 15.440 µs | 34.368 µs |
| 1 MiB | 7.787 ms | 136.816 µs | 649.712 µs |
| 16 MiB | 67.796 ms | 2.053 ms | 11.073 ms |

Sources: run.gAhxka0F and run.IwlrDZGa; full 2016-record matrices, three warmups
and 21 samples per cell. Independent range-TLBI run.Eg6d42zp measured 10.640 µs
at 4 KiB/live512 but 16.992 µs at64KiB; do not infer a universal range speedup.
The real retired-alias fault probe run.EotZaYml passed separately.
Linux lazy reservation is compared through actual materialization and release,
not mmap alone. Native eagerly zeroes physical backing. See linux/ for actual
VMA/fault/page-size/memory-pressure context and upstream Linux6.8 source pins.
These are samples from individual configurations, not confidence intervals.
The older comparison.json/html retain the first tranche only.

## Application and primitive evidence

The unchanged genuine Speedometer run.Gg79JOHr completed at23.65 runs/minute
versus the same-resource Linux30.49, up from architecture baseline6.458. It
includes incremental mappings/capability retention but predates range TLBI and
copy replacement. The30known Inferno errors recur; overall parity is not met.
Actual start/running/result images,480steps and original result JSON are in
native/evidence/speedometer-incremental/. Most remaining suite loss is synchronous;
this motivates measurement, not a claim that a particular subsystem dominates.

ADR0100 compares actual C memory symbols against pinned Arm general-purpose
scalar routines. The private candidate run.mqRCCOqX passed correctness and
1296timing rows; its original wrapper rejected the additional matrix and remains
recorded as failed. Corrected production run.xvwPZPQ7 passes both complete
matrices, overlap and guarded boundaries. Production symbols resolve to the
pinned routine; details/provenance are in memory-primitives/. Full-browser
production validation completed at24.25 in run.JuewUQ9P, with known Inferno
errors and the raw diagnostic status retained; Linux remains30.49. Zero/fill coverage and a
Linux libc comparison extend the general subsystem measurements.

Small allocation overhead still exceeds Linux; physical fragmentation, allocation
policy, zeroing and synchronization need evidence before further design choices.
No claim of optimal design, Linux parity, SMP support or accelerated graphics.

Comparison correction: retained Linux compile_commands.json.gz contains a later
`-march=native` overriding `-march=armv8-a`; Linux also uses libstdc++, versus
native libc++19.1.1. Same engine revision/resources/compiler version is not an
identical effective C++ build. Preserve30.49 as the observed Linux system result,
but do not attribute the full remaining gap to OS implementation. A controlled
code-generation/library comparison is still needed. No reference was weakened
or result replaced to improve the apparent native score.

Latest general allocator validation: indexed frame accounting passes independent
model histories, the largest mapping profile, ordinary display, and genuine
browser integration. run.VEuzaij5 completed at24.30 with recurring Inferno errors;
run.hMadtWk0 passed manual Google HTTPS/search/scrolling. Evidence is retained in
native/evidence/speedometer-indexed and google-indexed. General allocator scaling
improved, but no browser-score gain is established. See ADR0102 and frame-pool/.
