# ADR0094 — ARM static C++ image startup

Status: implemented and narrowly verified; full C++ activation pending.

The ARM linker now retains the same owned section classes used by the working
x86 image: read-only lifecycle arrays/unwind records, explicit libc++ override
bounds in RX, initialized and zero-fill TLS templates in the data LOAD with a
PT_TLS header, and separate ordinary BSS. All existing page-aligned image
boundaries and four LOAD permissions remain intact.

The ARM `cxx_image` adapter validates EM_AARCH64, actual LOAD coverage, TLS
geometry, bounded copied template and lifecycle entries. Callback addresses must
be four-byte aligned inside RX, and loaded callback arrays are compared against
the authenticated original before typed views are returned. Startup is once-only.
The adapter does not execute constructors; the native runtime retains that order.

The retained genuine ARM libc archive has **no GNU IFUNC definitions**, unlike
the x86 archive. This adapter therefore admits no unresolved runtime relocations.
It does not apply x86 IRELATIVE number 37 or a guessed resolver calling convention
to ARM. Future actual ARM archive imports requiring relocation are a concrete
integration blocker requiring their own ABI implementation; no successful browser
closure is claimed here. Static local-exec TLS relocations remain linker work.

ARM context helpers now expose actual TPIDR_EL1, SP and FPCR/FPSR observations and
FP control installation. No numeric observation grants stack/TLS ownership. They
complement the existing context-switch assembly that already saves those values.

Evidence: [focused fixture and guest](../tests/arm-cxx-image/README.md). Proposed
unsafe counts: new cxx_image 11, ARM context 11. Registration and independent
source review remain pending; no broader policy or browser acceptance claim.
