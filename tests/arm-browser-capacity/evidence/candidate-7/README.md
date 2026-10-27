# Candidate7 integrated sorted-identity/clock/startup audit

Single Spark3 build-only `run.jMIfhXtV`, invocation
`run-1793099664299741261-131497`, passes at max8 jobs. No guest was run by this
task. Exact source/ELF pins, complete build output, selected actual prologs and
direct calls are retained separately from prior failures/candidates.

Snapshot includes owned ARM PTP clock integration, sorted physical identity
index, Google-only static blocks/canonical leaf runs, MAP/EXTENT/anonymous4096,
TABLE_PAGES2048, RAM2GiB, bootstrap4MiB, initial owner8MiB, worker floor4MiB and
remaining mapping guard2MiB. Ordinary profiles retain prior bounds.

| Actual final function | Frame bytes |
|---|---:|
| kernel_main |1122480|
| takeover_inner |987376|
| browser_guest::setup |3558496|
| browser_guest::enter |7328|
| scheduler entry / Foreign::enter |80 /16|
| extend_mapping_inner256 |535008|
| preflight_extension256 |442864|
| publish_extension256 |701072|
| change_owned |1328416|
| inspect_tree |100608|
| IdentityIndex2048::new |16432|
| IdentityIndex2048::resolve |16|
| Walker::walk |368 per level, max4|
| canonical_leaf_run |80|

The constructor's nested sort is explicitly accounted for. Actual emitted
quicksort frames are336 bytes; ipnsort144, pivot recursion64, insertion32 and
heapsort16. Pinned Rust source sets limit=2*floor(log2(length)), at most22 for2048
identities; each recursive quicksort decrements it and falls back to heapsort at
zero. Conservatively23*336 +4*64 +144 +32 =8160 bytes, rounded up to8192.
Pivot recursion divides its section length by8. `sort-depth-source.txt` retains
exact toolchain source hashes/excerpts supporting these bounds. No arbitrary
unbounded sort recursion is assumed.

Index-construction inspection bound =100608 +16432 +8192 =125232 bytes.
The alternative walker chain (100608 +4*368 +80) is smaller; constructor and
walker are sequential phases, not nested together.

Affected bootstrap bound = main1122480 + smoke464 + runtime176 + change1328416
+ inspection125232 =2576768 bytes (~2.46MiB), leaving1617536 under4MiB.
Takeover and boot preparation chains are smaller.

Browser metadata bound = native host160 + runtime176 + change1328416 +
inspection125232 =1453984 bytes (~1.39MiB), leaving643168 under the2MiB remaining
guard. Map/publication is smaller: host416 + runtime288 + extension535008 +
publication701072 + inspection125232 =1362016. Preflight/publication are siblings
and are not summed.

Actual startup chain = scheduler80 + Foreign16 + enter7328 + setup3558496 =
3565920 bytes. Even conservatively adding the metadata bound while setup remains
live totals5019904 bytes (~4.79MiB), leaving3368704 under the8MiB initial owner.
setup returns before foreign C++entry; dispatcher/kernel_main frames do not
remain on this genuinely switched owner stack. This fixes the prior audit's
startup omission without weakening the2MiB guard. `audit.py` now includes
browser_guest, scheduler entry, IdentityIndex and canonical/span helpers.

These are finite changed-path bounds, not a universal guarantee for arbitrary
future C++ recursion, panic paths or already-consumed caller stack. Guard pages,
actual remaining-stack admission and strict ownership checks remain necessary.
Parent owns live Google/Speedometer acceptance.
