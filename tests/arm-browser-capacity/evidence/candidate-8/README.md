# Candidate8 integrated virtual-intention lookup audit

Single Spark3 browser-speedometer build-only `run.18ikWSGL`, invocation
`run-1793100413306066360-275905`, passes max8 jobs. No guest or server/port was
started by this task. Existing live guest remained independent. Exact source/ELF
pins, full build output and actual prologs/direct calls are retained here; all
prior candidate/failure evidence remains separate.

Bounds remain bootstrap4MiB, initial owner8MiB, worker floor4MiB and remaining
mapping guard2MiB. MAP4096 and TABLE2048 remain unchanged. Snapshot includes the
parent-reviewed sorted borrowed-intention lookup with all existing fresh checks.

| Actual function | Frame bytes |
|---|---:|
| kernel_main |1122480|
| takeover_inner |987376|
| browser_guest::setup |3558496|
| browser_guest::enter |7344|
| scheduler entry / Foreign::enter |80 /16|
| extend_mapping_inner256 |535008|
| preflight_extension256 |442864|
| publish_extension256 |701072|
| change_owned |1328416|
| inspect_tree |133376|
| ManifestLookup4096::new |32832|
| ManifestLookup4096::get |16|
| IdentityIndex2048::new |16432|
| Walker::walk |368 per level, max4|
| canonical_leaf_run |80|

Manifest sorting emits384-byte quicksort frames,144 ipnsort,64 pivot,32 insertion
and16 heapsort. The same pinned Rust source (`sort-depth-source.txt`, retained
from candidate7 on the identical installed toolchain) bounds4096-element sort
partitions to24; conservatively25*384 +4*64 +144 +32 =10032 bytes, rounded up to
10240 (10KiB). Constructor plus sort is43072. Identity constructor plus its8KiB
sort bound is24624, smaller. Constructors and walker run sequentially, not nested
with one another. Inspection bound is133376+43072=176448 bytes; normal walker
branch133376+4*368+80 is smaller. Canonical_run was included in audit selectors;
it is inlined in this ELF.

Affected bootstrap = main1122480 + smoke464 + runtime176 + change1328416 +
inspection176448 =2627984 bytes (~2.51MiB), leaving1566320 under4MiB. Startup
takeover and preparation chains are smaller.

Browser metadata = conservative native host160 + runtime176 + change1328416 +
inspection176448 =1505200 bytes (~1.44MiB), leaving591952 under the2MiB remaining
guard. Map/publication is smaller:416+288+535008+701072+176448=1413232.
Preflight and publication are siblings, not summed.

Actual startup = scheduler80 + Foreign16 + enter7344 + setup3558496 =3565936.
Conservatively adding metadata gives5071136 (~4.84MiB), leaving3317472 under8MiB
owner. setup returns before foreign C++entry; dispatcher frames do not remain
on the genuine switched task stack. Worker4MiB floor/remaining guard are intact.

This is a finite changed-path audit, not a bound on arbitrary C++ recursion or
panic paths. Guard pages and actual remaining-stack checks remain essential.
Parent owns live workload and clock-boundary acceptance. No local build/test or
production source edits were performed by this task.
