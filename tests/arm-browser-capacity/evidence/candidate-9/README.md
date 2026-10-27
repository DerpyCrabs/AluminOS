# Candidate9 Google owned-VA arena capacity audit

One integrated Spark3 browser-speedometer build-only `run.I453ahQe`, invocation
`run-1793101334022455938-447134`, passes max8 jobs. No guest/server/port or
production edit was performed by this task. Full build, exact source/ELF pins,
actual prologs/direct calls and summary remain independent of earlier evidence.

Parent selected Google-only owned-VA hole Arena4096 (MAP_CAPACITY), replacing128.
Ordinary/x86 bounds remain unchanged. This covers finite retained free-hole
metadata rather than promising arbitrary fragmentation success. Existing
quarantine/fatal ownership behavior is unchanged. Diagnostic evidence from the
still-live previous run.h1XevtdL is explicitly a byte snapshot (not a final log
hash); it shows forgotten-hole counts growing through1024 before this candidate.

| Actual final frame | Bytes |
|---|---:|
| kernel_main |1503408|
| takeover_inner |1082624|
| browser_guest::setup / enter |3558496 /7344|
| scheduler entry / Foreign::enter |80 /16|
| extend_mapping_inner256 |535008|
| preflight_extension256 |442864|
| publish_extension256 |701104|
| change_owned |1328432|
| Runtime::map_owned |336|
| inspect_tree |133376|
| ManifestLookup4096::new |32832|
| IdentityIndex2048::new |16432|
| Arena4096::release / remove |16 /16|

Compared with candidate8, main grows380928 bytes (multiple Active copy
 temporaries), takeover95248; change16, publication32 and map runtime48. The
actual compiled copies, rather than just the~95KiB larger Active type, are
included in the chain accounting. The expanded audit includes owned_ranges.

Inspection bound remains176448:133376 + ManifestLookup constructor32832 +10240
sort allowance. Identity construction and walker are sequential smaller branches.
Sort prologs/depth basis remain as candidate8 on the identical pinned compiler;
retained source excerpt/hash file explains4096-entry24-partition recursion limit.

Affected bootstrap = main1503408 + smoke464 + runtime176 + change1328432 +
inspection176448 =3008928 bytes (~2.87MiB), leaving1185376 under4MiB. Takeover
chain main+takeover+inspection is2762480, smaller. Browser startup dispatch uses
a genuinely separate stack; its setup frame is not nested under kernel_main.

Browser metadata = host160 + runtime176 + change1328432 + inspection176448 =
1505216 bytes, leaving591936 under2MiB remaining guard. Arena release16 is
smaller than inspection; no additional N-sized runtime temporary appears there.
Map/publication =416+336+535008+701104+176448=1413312, smaller; preflight and
publication are consecutive siblings.

Startup =80+16+7344+3558496=3565936. Even conservatively adding metadata yields
5071152 bytes, leaving3317456 under8MiB initial owner. Worker floor remains4MiB,
bootstrap4MiB and remaining guard2MiB. TABLE2048/MAP4096 remain unchanged.

This is a finite changed-path audit, not proof against arbitrary future C++
recursion or panic-path usage. Actual guards and stack admission remain required.
Parent owns live working-set/table-retirement/Speedometer acceptance.
