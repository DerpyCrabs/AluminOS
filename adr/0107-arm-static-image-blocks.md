# ADR0107: aligned ARM static image and exact-permission blocks

Status: implemented; focused host verification and native startup pass. Application
measurement completes28.00, below Linux30.49. Dynamic owned mappings remain 4 KiB.

The fixed OS image has large immutable executable/read-only regions. Its former
physical base was incongruent with its virtual base modulo 2 MiB, so the existing
bootstrap selector could not use large leaves there. Engine archives need not
change to fix image placement and translation.

ARM linking now requests PT_LOAD alignment 2 MiB. The pinned Limine12.9.4 loader
uses the maximum nonempty PT_LOAD alignment for the affine physical allocation.
Its release archive SHA remains9880cc04681262214db9b824ed8a5c55296955027d8caa9f55ab52a6dd85d6a0.
Sources: https://github.com/Limine-Bootloader/Limine/blob/v12.9.4/common/lib/elf.c
and https://github.com/Limine-Bootloader/Limine/blob/v12.9.4/common/mm/pmm.s2.c .
Actual guest placement is verified independently; the source version alone is
not treated as proof of the loaded physical address.

Section boundaries, TLS template and callbacks stay unchanged. The ELF checker
requires architecture-specific LOAD alignment, offset/address congruence and
complete exact-permission section coverage. ARM startup accepts only the
existing4KiB or new2MiB LOAD contract and requires physical/virtual congruence.
TLS alignment remains independently bounded to4KiB. x86 linking stays4KiB.

The ARM platform selects the inactive bootstrap mapper with Normal RO, RW and RX
2MiB blocks; the generic mapper remains opt-in.
Every block must fit wholly within one manifest intention with exact physical
identity and effective permissions; boundaries and holes retain4KiB leaves.
No writable-executable permission is introduced. Actual descriptor inspection
counts RO/RW/RX blocks separately. The transition, dynamic owned mapping planner,
BBM protocol and ownership/quarantine contracts are unchanged. No new unsafe
code or VM configuration is introduced.

Focused tests cover permission-specific interiors/edges, boundary/hole forgery,
leaf/ancestor permission corruption, default4KiB behavior and runtime mappings
beside immutable blocks. Both4KiB and2MiB linked C++ fixtures validate callbacks
and TLS; unsupported alignment and incongruent2MiB placement are rejected.
The x86 linker fixture and source policy pass at their retained source states.

First guest run.8s1hrvJK confirms physical0x227800000 but fails the former4KiB-only
C++ validator; retained separately. Corrected run.NcoUNqqA passes startup and
allocation checks with19RX,67RO and4060RW blocks. Genuine Google HTTPS/search and scrolling pass. run.Mlnea9xg completes
Speedometer2.0 at28.00 (480steps), close to the prior27.94; no significant
performance improvement is inferred. General platform activation passes
foundation run.uvmXPCzq.
