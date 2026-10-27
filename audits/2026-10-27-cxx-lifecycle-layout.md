# C++ lifecycle layout correction review

Reviewed by the parent integrator, who did not implement this correction.
Scope is the three-file fix following retained invocation
`run-1793049937020291108-3605769`; this is not guest acceptance.

No consequential source blocker found. `arch/x86_64/linker.ld:30` separates
the three immutable lifecycle arrays from ordinary rodata without changing
the RO/NX LOAD or its page-aligned manifest boundaries. Priority ordering and
the callback symbols consumed by `cxx_image` remain intact. The inherited
SHF_WRITE metadata does not grant write access: PT_LOAD and the owned mapping
manifest remain read-only.

`scripts/test-kernel-layout.py:49` restricts the exception to exact array
names/types, symbol extents, entry alignment, permitted flags and the immutable
range. Line 72 additionally requires the containing LOAD to have exactly R
permissions. Ordinary writable rodata/orphans and executable arrays still fail.
The runtime startup helper separately validates the actual callback entries
against the frozen original ELF and executable image range before exposure.

Inspected saved `tests/cxx-layout/evidence/red.log`, both LLD green logs,
negative controls, `actual-layout.log`, `actual-readelf.txt` and source deltas.
Current linker/checker hashes match the recorded after hashes. The genuine
relinked ELF is recorded as
`862a7a46e2ec1689a8eccfef9d82c1cba5d99228fe96083a199f703e2f715ee8`.
No checks were repeated by this review. No unsafe-budget changes are needed.
Original failed artifacts remain unchanged; actual C++ execution remains pending.
