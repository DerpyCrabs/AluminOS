# ADR0103 — Explicit ordinary-RAM C/C++ compilation policy

Status: opt-in build candidate. Real Google interaction and full Speedometer2.0
complete for both policies. Remaining provenance coverage is explicit; default
activation is unchanged.

The accepted native browser closure uses ARMv8-A and strict alignment. Removing
an unnecessary alignment restriction is a platform question, not a benchmark
special case. First reconstruct the complete pinned closure, retaining accepted
libc/thread/allocator and native-surface semantics. Build a strict baseline and
an ordinary-RAM candidate in distinct directories and sysroots. Do not replace
accepted input14 or its locks until closure and guest verification pass.

`ALUMINOS_NORMAL_RAM=1` selects `-mno-strict-align` for AArch64 C/C++ through
the CMake, Meson and browser flag producers. Default remains strict; other
architectures retain their policy. CMake assembly flags remain strict. Preserve
ARMv8-A, AAPCS64, EL1/local-exec TLS, no outline atomics and libc++19.1.1. This
does not enable newer ISA features, relax atomic alignment, or change ABI layout.
Build policy and recipe hashes are fixed for each isolated build; resume cannot
silently mix policies. Generated headers must come from those configurations.

The pointer contract is ordinary Normal RAM for all C/C++ closure accesses,
including native surface pixels. Device registers, firmware and uACPI remain
outside this toolchain policy; Rust presentation/device callbacks keep their
width, alignment, volatile access and ordering rules. Existing boot admission
requires SCTLR_EL1.A=0 and enables/probes baseline FP/ASIMD. Cooperative contexts
preserve the AAPCS64 callee-saved state; the current assembly IRQ path calls no
compiled code and uses no SIMD. Arbitrary preemption or compiled IRQ callbacks
would require a separate full interrupted-register preservation contract.

The clean recipe explicitly selects accepted ARM adapter14 instead of applying
later shared-adapter edits or old quit-layer pins. Allocator13 headers are placed
at their canonical mlibc/frigg locations before any target compilation, covering
transitive consumers. Accepted runtime headers are restored after header install.
The three accepted surface consumers receive their existing feature definition.
All libc translation units use fine sections to retain the accepted section-GC
link contract. Host generators are separate native Linux executables.

Preparation exposed GNU patch reverse-check auto-detection: a dry reverse check
could silently switch to forward application and falsely classify pristine
sources as patched. Explicit force on reverse checks prevents this. Failed
preparations remain separate from successful corrections.

Acceptance requires the complete ordered archive set, generated source/config
and assembly provenance, final closure link, real Google interaction and a full
official Speedometer2.0 run. Small-object allocation, GC, layout and rasterization
profiling follow; compiler settings alone do not establish a performance gain.
The Linux reference also differs in CPU target and standard library, so its score
is a system comparison, not an isolated OS attribution.

Fresh strict run.7GETYYtp scores24.13 and normal run.vdlhtbTD scores24.37, each
with10iterations/16suites/480steps and the same30known Inferno errors. The~1%
single-pair difference is not a consequential performance gain or a robust
variance estimate. Both run8GiB/1vCPU on Spark3 KVM. Retain this opt-in and
reproducible full-closure build rather than attributing the Linux gap to strict
alignment. The separate runtime-profile derivative measures remaining engine
costs without changing algorithms; it is not the score candidate.
