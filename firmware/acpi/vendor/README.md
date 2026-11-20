# Vendored uACPI

Official upstream: https://github.com/uACPI/uACPI
Pinned revision: c0edecef62bcac6ce3f783540099190bafadadda
Retrieved: 2026-10-26. Version header: 7.0.0.

`uacpi/include`, `uacpi/source`, and `uacpi/LICENSE` are copied from this commit; all files except `source/tables.c` and `source/io.c` are verbatim.
The applied two-line patch is recorded in
`patches/0001-propagate-table-install-errors.patch`. MIT license retained in `uacpi/LICENSE`.
Only barebones table code is compiled; other upstream sources are retained
for provenance and future review, not interpreter enablement.

## Applied patch rationale

Physical-table installation warned on lengths below the SDT header size but
continued, and unconditionally returned OK after verification/installation
failures. Reject the short length and propagate the actual status. Full uACPI
discovery fixtures reproduce the corrupt-SPCR-as-missing bug before the patch
and cover invalid lengths, checksums, and static metadata exhaustion afterward.
No interpreter or unrelated upstream behavior is changed. Reassess this patch
when updating the pinned revision; no upstream submission has been made.

The full interpreter build uses the status-returning SystemMemory hooks in
`patches/0002-propagate-mmio-status.patch`. A rejected firmware access
propagates to the AML caller without touching the target or halting the kernel.

`patches/0003-scope-system-memory-mappings.patch` maps the addressed field
for the duration of each SystemMemory access. A long-lived AML operation
region can span PCI configuration pages that a native driver later claims.
The host checks ownership when each field is accessed.
