# ADR0077 — Native Ladybird activation

Status: implementation; independent source review, final linked-image audit and
actual browser HTTPS/render verifier remain prerequisites to guest acceptance.
No successful page load, render, general component cleanup or restart is claimed.

## Activation ownership

`kernel/src/browser_guest.rs` copies the authentic ELF capture, relocation,
TLS-owner and scheduler sequence from `cxx_guest.rs`, which remains untouched.
The Browser image alone instantiates the 85 libc exports and six thread exports.
`browser_owner.rs` supplies the seven queue and three browser service exports via
its existing macros. Real entry.h functions and C++ response callbacks remain
external link dependencies in the frozen 76-archive browser group plus bridge.
No small Cxx entry or replacement response/pixel generator is used.

The public `capture` signature/result matches Cxx. The public unsafe `run` takes,
in order, permanent BootstrapHost/Frames, Prepared, boot Config, Verified resource
token, fresh NativeNet, network Config/Endpoint, actual classified physical-page
count, Console and Psci. Parent owns all feature/dependency/main/build wiring.
Browser skips the separate network probe and transfers the fresh network device
once, avoiding reuse of a prior TCP session's source-port identity.

Initial setup follows the existing boot mapping path to allocate a 4 MiB guarded
RW/NX browser stack and genuine same-image TLS Owner. The first task is
`Task::foreign`. Backend creation, VM configuration, resource installation and
runtime/owner construction happen on that actual stack, under the native heap
mask. The boot dispatcher is never accepted as a mapping-stack authority.

The image-owned read-only `Verified::bytes()` archive is parsed with the existing
`aluminos_filesystem::archive::parse` (96 members; 2 MiB per file). All descriptors
are imported atomically before any stdio/file capability or backend publication.
Temporary paths and vectors are dropped under the same mask. The largest real
resource is 1,997,612 bytes. Parent build authentication bounds the archive at
8 MiB and pins the complete 77-file resource input.

The runtime declares `/bin/Ladybird`, hostname `aluminos`, real boot physical-page
count and 100 sysconf clock units per second. The latter is declared personality
policy, not a measurement of APIC/HPET interrupt frequency. Finite capacities are
128 descriptors, 1,024 anonymous allocation records, 1,024 mapping records, 64 TCB
records and 64 scheduler slots including the initial task. Backend task/child
quarantine limits can exhaust earlier; failures do not imply POSIX compatibility.

The initial task registers its authentic scheduler identity and TCB before any
foreign execution. The registration occurs during native task startup, before
constructors, rather than on the dispatcher. Thread backend initial mapping/TLS
registration and its export activation precede constructors. VM admission checks
actual ThreadId, hardware FS, retained stack owner, actual RSP and 768 KiB remaining
mapper allowance. Child bounds come from `Backend::current_stack`; unknown IDs,
FS mismatches and dispatcher context are denied. The thread adapter receives the
same authenticated `mapping_stack` hook and enforces its own admission policy.

The real HTTP Manager, TLS entropy/time/roots, desktop window and output Frame are
owned by BrowserOwner. The 960×668 content viewport occupies a real 960×704 window
on the 1024×768 desktop. Only actual C++ frames populate content; BrowserOwner
presents the rendered desktop and releases the C++ frame on the owner thread.
OwnerRuntime and BrowserOwner activate before constructors can enqueue work.
The genuine helper publishes initial TLS before libc constructors run. No mask,
mutable service borrow or owning startup temporary spans constructors or entry.

## Execution and terminal behavior

The real entry starts `https://aluminos.test/aluminos`. Its numeric result is
logged; zero means navigation submitted only. The owner pumps one dispatch at a
time, reaps departed child tasks on its authentic stack, and yields to ready
children between pump calls. Queue waiting uses BrowserOwner's real WaitToken.
The dispatcher drives Host dispatch and scheduler deadlines, with bounded 50 μs
idle stalls and one scheduler switch per call.

`Exit` marks component terminal then exits the current actual foreign task. On
return to the dispatcher, the terminal flag prevents any other component task
from running or being admitted. All owners, saved contexts, pending captures and
live children remain quarantined forever. No fini, thread teardown, unload or
restart is attempted. The fatal hook uses only the retained atomic console gate,
direct port-backed console, board exit and halt; it never checks context, accesses
Host, schedules or unwinds, including after Host poison.

An unexpected initial ThreadExit is detected by genuine `try_join` and reported
as failure diagnostics, never success. Its stack/TLS wrappers retain immortal
owners and perform no unmap; only scheduler metadata drops under its native mask.
Ordinary child reap runs exclusively on the initial task, never dispatcher.
There is no TEST PASS or HTTPS-verified marker in this module. Acceptance remains
explicitly unavailable until parent installs and runs an actual browser verifier.

## Verification and remaining gates

Focused Spark2 tests cover malformed/truncated/duplicate/traversal/nonregular and
oversized archives, the actual maximum file, and the pinned 77-file archive using
the production shared parser. The initial absent-module red and historical
superseded parser results are retained and explicitly distinguished in the test
README. No local build/test, ARM, VM/QEMU, agents or commits were used.

Parent owns independent activation source audit, exact unsafe budgets and final
browser acceptance. Thread capacity-failure drop ordering remains a separately
owned scheduler review gate. Source/object/link checks do not prove TLS network
traffic, page execution or rendered output in a guest.

The parent-wired release x86 object compiled on Spark2 with real frozen input
authentication enabled. Symbol inspection confirms exactly 85+6+7+3 definitions
and genuine unresolved C++ entry/response/thread-helper dependencies, with no
small Cxx entry dependency. See `tests/browser-activation/evidence/x86-tested.sha256`
for the precise integration snapshot. This predates the separately owned
scheduler capacity-failure destruction fix and is not its validation. Final
strict link remains parent-owned.

### First actual x86 activation diagnostics (2026-10-27)

The 76-archive strict link now succeeds with genuine libc++ override bounds.
First guest failed before activation: 2,024 init callbacks exceeded the original
256-entry parser bound. The finite bound is now 2,048 (ADR0061), with a real-ELF
red/green test and all existing pointer/range checks retained.

The second guest, ELF `ca738582d028bbf6b825bbeb6ca41c2244e912e3eb1b558fffa3aeffff2c881f`,
reached owned dispatch, resource setup, TLS publication, constructors and actual
browser entry. It logged a Fontconfig `/res/fonts.conf` open failure and hit the
90-second diagnostic deadline. Its capture is the old bootstrap panels, not
browser output. Full failure evidence is under
`tests/browser-build/evidence/second-guest`.

Source inspection of the pinned Fontconfig `FcOpen` shows `O_LARGEFILE` is
unconditionally added when available. Pinned x86 mlibc defines it as 0100000;
our runtime rejected that flag. The focused regression reproduced Unsupported,
then passed after admitting it with existing 64-bit native file offsets.
O_DIRECT and unknown flags remain unsupported. The pinned target header compile
also asserts sizeof(off_t)==8. This fixes a concrete caller contract mismatch;
its guest effect and later browser startup still require runtime evidence.
