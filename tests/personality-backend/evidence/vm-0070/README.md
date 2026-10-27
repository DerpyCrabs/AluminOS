# ADR0070 verification

Spark3 verify-vm.py: five real assertion-red mutations, restored-source green,
then final-source green after production-only native error hardening. The pin
mutation aborts at a non-unwinding C boundary; it is not a hardware fault probe.
All host runs are native with -j8; no ARM target is compiled. Runtime host tests
remain 15; backend tests are 14. Original logs and source hashes are preserved.

Spark2 verify-vm-x86.py: actual test-cxx Host/Frames/Scheduler/Backend, real frozen
CXX archive inputs from the parent's positive owned-VM guest. An isolated-copy
main.rs appendix (vm-fixture.rs) retains genuine opt-in admission/allocation code;
no fake callback is created or run. Final compile preserves panic=unwind. Exactly
85 C definitions, additional Rust fixture symbols, object hash and source hashes
are retained. The first x86 object log predates terminal Host-error hardening;
x86-fixture.log / x86-tested.sha256 are final. No link/activation/browser/GC/fault
claim. The ABI85 evidence is runtime/evidence/vm-0070-abi.

native-dependencies.tar.gz contains matching read-only dependency source from
that exact Spark2 compile checkout (including Host, Frames, owner, scheduler,
filesystem, original restored main, manifests and scanner). The additional main
fixture is separately retained. This dependency selection is for source review,
not a claim to contain the whole transitive toolchain/sysroot/build input closure.
The original Host provenance and pre-VM capability archive remain untouched.

caller-inputs.json and callers.txt capture actual source/build-config identities
and the inspected allocation/mapping routes. AnonymousBuffer's native allocation
change is pinned separately by toolchains/cxx/native-memory/anonymous-buffer.patch;
no change to that patch was made here. The source scanner only counts unsafe tokens
with comments/literals masked; no unsafe policy edits or policy acceptance claim.

A stale temporary path in the first dependency tar command failed; the retained
archive was recreated without that nonexistent path and its members were hashed.
No build/test result depended on that packaging correction.
