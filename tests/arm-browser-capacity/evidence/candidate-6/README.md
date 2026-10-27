# Candidate6: Google4096 metadata bounds and4MiB stacks

Real Google search run.MxS0uTZm exhausted the finite2048-entry manifest,
requesting74 pages at1822 live owned mappings/212560 live pages/3167 lifetime
maps. `previous-failure.txt` retains the exact serial digest and failure tail;
all earlier candidates remain separate.

Google-only policy selects4096 manifest intentions,4096 numeric partition
extents and4096 libc anonymous allocation slots. Limine requests4MiB bootstrap
stack; actual worker allocations are floored at4MiB and the central current-stack
mapping admission requires2MiB remaining. The4MiB initial owner,2GiB RAM and2048
table pages remain unchanged. Ordinary/x86 branches retain their previous bounds.
No ownership/alias/guard authority, observer logic or timeout was weakened.

The single integrated Spark3 build-only passes at `run.0c0HKbKV`, invocation
`run-1793098696210658766-4140296`, max8 jobs. Snapshot includes the parent's
Google-only static-block/canonical-leaf-run opt-in and count log, plus the
stable Speedometer retention helper checkpoint. No guest was run by this task.
The separate failure remains preserved; this is not workload acceptance.

Actual final ELF frame evidence (`frames.json`, `elf.sha256`) shows:

| Function | Bytes |
|---|---:|
| kernel_main |1122480|
| takeover_inner |954560|
| FrameOwner::acquire |98496|
| boot_manifest |327840|
| prepare_with_shared_firmware |334064|
| extend_mapping_inner (256) |535008|
| preflight_extension (256) |426464|
| publish_extension (256) |701072|
| change_owned |1312096|
| inspect_tree |67824|
| Walker::walk |352 per level, max4|
| canonical_leaf_run |80|
| validate_span |0|

Affected bootstrap maximum: main1122480 + smoke464 + runtime176 + change1312096
+ inspect67824 +4*352 + helper80 =2504528 bytes (~2.389MiB), leaving1689776
bytes (~1.612MiB) under4MiB. Boot preparation and takeover chains are smaller.

Affected browser change chain uses the conservative160-byte native host boundary
+ runtime176 + change1312096 + inspect67824 +4*352 + helper80 =1381744 bytes
(~1.318MiB). It leaves715408 bytes (~698.6KiB) under the2MiB remaining-stack
guard. Worker/initial-owner4MiB usable stacks give room for previously consumed
caller stack while still requiring that guard. Map/publication is smaller:
host416 + runtime288 + extension535008 + publication701072 + inspect67824 +
4*352 + helper80 =1306096 bytes. Preflight/publication are consecutive phases,
not additive sibling frames. BBM closure10304 is smaller than inspection.

This audits the affected finite metadata paths, not arbitrary future C++
recursion. The genuine remaining-stack check, guard pages and bounded ownership
protocol remain necessary. `source-manifest.json` authenticates the exact frozen
source; `summary.json` records policy and source pins. No local build/test ran.
