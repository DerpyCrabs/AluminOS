# ADR0100 — Native memory primitives

Status: private-candidate and production correctness guests complete; actual
production ELF aliases/readback verified. Genuine browser completed24.25 versus
Linux30.49, with known Inferno errors. Fill/zero measurement is separate work.

After incremental mappings the genuine Speedometer score is23.65 versus Linux
30.49. Per-suite comparisons show most remaining loss in synchronous work, not
uniformly slower async intervals. The linked native memcpy/memmove resolve to
Rust compiler_builtins generic AArch64 code: eight-byte loops, with byte loads
and reassembly for misaligned source under strict-align. This is evidence to
benchmark the foundational primitive, not proof it dominates browser runtime.

Pin Arm's permissively licensed ARMv8-A scalar memcpy/memmove routine, retain its
source/license/provenance, and preprocess with the accepted Clang on Spark1.
First link private names and compare actual indirect calls to existing symbols
inside the genuine guest. No altered global strict-align policy or compiler pin.
The routine uses only caller-saved general registers, no SIMD, stack, runtime
services or DC ZVA. Its standard C extent/lifetime contract requires ordinary
Normal RAM; MMIO remains explicitly volatile. Admitted SCTLR.A=0 permits the
unaligned loads without changing control state. Production replacement requires
correctness/overlap/boundary evidence, measured benefit, strong-symbol readback
in the final ELF and a full unmodified Speedometer rerun. memset is separate:
upstream's SIMD/DCZVA requirements are not silently imported.


run.mqRCCOqX completed both matrices and MEMORY-PRIMITIVES PASS. Canary checks,
both overlap directions, all0..256 lengths/offset combinations and exact guarded
allocation boundaries passed. The initial wrapper rejected the additional JSON
records as extra mapping rows; its failure is preserved and a separate classifier
now checks both exact matrices. No timing is reconstructed or fabricated.

Measured candidate/current gains are about3–9x at4KiB–1MiB depending on alignment;
16MiB aligned copies are bandwidth-bound (~1.05x), unaligned ~2.7x. This supports
production C symbol overrides while retaining unchanged browser/compiler pins.
The assembly entry rejects SCTLR.A before invoking any Rust, rather than changing
it or relying on later admission. Limine's Normal-memory kernel/stack contract and
ordinary C-memory pointer validity apply before and after takeover; device MMIO
access remains separate. Strong aliases are explicit and final ELF symbol/code
readback is mandatory. SIMD/DCZVA memset remains unchanged.
