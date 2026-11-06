# Browser activation checks

`python3 -B tests/browser-activation/test_runtime_capacity.py` executes the actual
BrowserGuest executor constructor with a host contract backend: 1,281 queued
timers must retire in order without inline callbacks/destructors. It also checks
the actual SMP HTTP reservation. Browser foreign work can spill into available
memory; explicit fixed-capacity executor tests retain their bounded constructors.

Only Spark2/3; maximum eight jobs. No VM or guest acceptance.
`verify-spark.py` builds focused Rust tests for the actual shared filesystem tar
parser and validates the frozen resource tar when ALUMINOS_RESOURCE_TAR is set.
The successful production-parser run is `evidence/green-shared-parser.log`:
five tests, including all 77 real files, 6,562,808 payload bytes and a 1,997,612-byte
maximum file. No copied earlier evidence is used.

`red-missing-activation.log` is the first run before browser_guest.rs existed.
`green-parser.log` and `green-frozen-resources.log` are historical results for an
initial duplicate parser, removed when parent pointed out the existing working
filesystem archive parser. They are not evidence for the final implementation.

Current browser builds use `scripts/remote.sh` with an authenticated current-engine
manifest; see [the current port](../../toolchains/cxx/current/README.md).
The obsolete snapshot compile launcher has been removed. Earlier object/link
inventories remain under `evidence/` as historical results, not current acceptance.
