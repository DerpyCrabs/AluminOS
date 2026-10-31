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

`compile-spark.sh` compiles the actual parent-wired snapshot as a release x86
object with frozen genuine browser archives discovered and authenticated by the
real build script. No fixture replacement backend, main or build script is used.
The `-Zno-link` object step intentionally does not claim final archive resolution.
Parent owns the strict final link and independent source/guest verifier gates.

The only final wiring required is parent-owned: Browser includes browser_guest
instead of cxx_guest, aliases capture, then calls the original agreed run API with
a fresh native device/route and authentic boot inputs. No extra dispatcher-stack
argument is required; child reap runs on the actual initial browser stack.

The real release object compile passed on Spark2. `inspect-spark.py` confirms
85 libc exports (including the unversioned `aluminos_libc_executable_path`), six
thread exports, seven queue exports and three browser service exports. It checks
genuine unresolved C++ entry, response and thread-helper dependencies and absence
of the small Cxx entry. `x86-tested.sha256` identifies all production integration
sources, including the scheduler revision before its pending capacity-drop fix.
`stack-prologues.txt` retains real release-object prologues, not guest stack
high-water measurements. Initial setup reserves approximately 0xa7000 bytes plus
its small remainder/callee frames; the retained browser stack is 4 MiB.
