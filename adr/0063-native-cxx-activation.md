# ADR0063: First native C++ image activation

Status: implemented preparation; x86 source review and guest acceptance pending.

The first execution target is the genuine pinned AK String/LibURL entry. It
exercises the same libc/native ownership boundary needed by Ladybird. It is not
a substitute browser, HTTP renderer, or proof that LibWeb executes.

The Cxx image inherits the authenticated Network fixture: actual native host
HTTPS must complete first, and the host retains the finite clock-window and
scanout checks. C++ inputs are independently pinned archives plus the actual
mlibc allocator bridge. The kernel extracts bounded owned metadata from Limine's
original executable file before page-table takeover; no file borrow survives.
Its loaded image and all callback/relocation targets remain in the retained
owned mappings. IFUNC resolution precedes any C++ helper or constructor.

The supervisor assigns its only foreign-image component ID, then prepares a
scheduler identity before constructing that task's real variant-II TLS/TCB.
The initial TCB uses the actual final ELF template, compiled upstream layout,
genuine helper and hardware entropy. The native runtime is published once,
and task/name/TCB registries are populated only after successful task publication
and before dispatch. Scheduler FS installation precedes the genuine libc TLS
readiness helper; preinit and sorted init callbacks precede the entry. Fini
runs while the task, TLS, allocator and native services are still alive. Returning
to the dispatcher and joining are verified before reporting completion.

Native output owns the transferred console permanently and serializes mutable
access. The context predicate checks actual installed xAPIC CPU/depth before the
Host's nonpanicking foreground query. The wall hook uses the same qualified
finite v3 clock. Allocator and table setup hold the real Host mask; no mask or
mutable state borrow spans scheduler dispatch or a C++ callback.

## Deliberate scope and next required work

The initial image is resident: its 1 MiB stack, TLS, runtime and services remain
owned and retained after fini. There is no unload/reclamation claim. The stack
has no guard pages; it is only for this finite fixed-entry experiment. General
browser threads require guarded stack authority and personality thread teardown.
The returning Rust task does not authorize ThreadExit to abandon Rust frames;
that path remains restricted to the scheduler's foreign-task contract.

No C++ component-crash recovery, LibJS low-address arena, resource filesystem,
full browser bindings, or system IME integration is established by this entry.
The full original goal and architecture obligations remain open. Cxx diagnostics
are stage markers; only the complete verified result after join is success.

## Current evidence

The actual wired `test-cxx` kernel compiled/linked on Spark2 at
`cxx-activation.M2DU7TG7`, 16.93 seconds. Its final ELF SHA-256 is
`5feb0fef8ae25278cd562d98357c86f78f52b90c0b953279634f3e636f653dda`.
It retains the genuine strcmp IFUNC relocation. No guest was executed by that
compile. The earlier link-only experiments and their failed layout artifacts
remain under ADR0055; they are not relabeled as activation success.
