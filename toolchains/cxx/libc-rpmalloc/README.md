# Opt-in rpmalloc native port

Pinned rpmalloc2.0.1 commitbeef233c176b235587c0145f765e4316e5ca60d1,
archiveSHA256085182699f556b8aa303bd99592e21a04e4348b36ff30045bb694cc7ff151410.
Select upstream MIT license, retained in the archive. prepare.py verifies the pin
and transforms only a new source copy with exact single-occurrence replacements.

The default accepted allocator is unchanged. Private diagnostics and a separate
opt-in public replacement use this port. Native map callbacks
use exact aligned PageLease-backed AnonAllocateAligned/AnonFree, with offset0,
truthful mapped size, fresh zeroing and eager commitment. Decommit is disabled
in configuration and build; unexpected commit/decommit requests fail. Startup
rejects default POSIX mapping fallback and unimplemented huge-page policies.
It does not pretend to provide address-space reservation or partial unmap.

Foreground initialization uses the accepted sole-initial-owner contract and
preserves errno. Internal mlibc TLS-key wrappers avoid early GlobalConfig tracing.
Native thread identity is the stable compiler TLS address, not a Linux register
assumption. Key-operation failures terminate instead of being ignored. Ordinary
thread destructors release heaps; diagnostic counters observe actual cleanup.
Clock/sysconf/yield go directly through the existing personality interface.
No new authority or unsafe Rust boundary is introduced.

compile-probe.py compiles only private objects on Spark2 with pinned accepted
ABI flags. build-trial.py --rpmalloc-smoke links a private diagnostic alongside
the existing public allocator, modifies only the OS entry adapter, and verifies
all74 Ladybird/dependency archives unchanged. The guest probe exercises valid
allocation sizes, usable size, alignment, realloc contents, dirty reuse/calloc,
unique live allocations, foreign frees, creator exit/late free/reuse and actual
large owned unmapping. It is not a complete public allocator ABI acceptance.

Evidence: tests/runtime-performance/allocator/{alternatives02,rpmalloc}/.
The public replacement is in ../libc-rpmalloc-replacement and selected only with
build-trial.py --rpmalloc-replacement. It rebuilds every allocator-header consumer
and the bridge together. The companion --rpmalloc-api-smoke verifies native
startup, failure preservation, errno, alignment and thread lifecycle; it is omitted
from benchmark candidates. Corrected public-native03 additionally verifies real
Google search and scrolling. No browser performance acceptance is implied.

The public interface permits alignment beyond upstream's 256 KiB limit. Direct
aligned results remain strictly within the first 256 MiB span; the huge-allocation
metadata mask must therefore be SPAN_MASK, not the upstream 16 MiB page mask.
Larger alignments use a prefix within a same-family allocation. The focused old
failure and corrected test are retained in rpmalloc/alignment-correction.

Downloaded upstream archives are ignored build inputs, retained locally rather
than committed. `prepare.py` enforces the exact archive SHA256 and source root;
provide that pinned input beside `compile-probe.py` before building on Spark2.
Existing remote artifacts remain under `/home/crab/Projects/AluminOS-rpmalloc-runtime01`.
