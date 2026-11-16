# ADR0111: explicit ARM image ISA requirements

Status: implemented admission/build contract; focused policy checks and positive
KVM/negative TCG foundation guests pass. Full LSE browser rebuild in progress;
no browser performance or activation claim.

The user permits rebuilding unchanged Ladybird sources for OS/runtime CPU
support. Linux's retained comparison uses CPU-specific compilation; AluminOS's
C++ closure has used ARMv8-A. This experiment selects only `armv8-a+lse`, not a
host-native target, and keeps benchmark and engine source unchanged. The prepared
19,393 Ladybird source files match the accepted normal-RAM preparation exactly.

LSE is identified by ID_AA64ISAR0_EL1.Atomic. The boot entry checks the admitted
EL1 context, then accepts known Atomic encodings2/3 for an LSE-required image;
other values stop in the existing early halt loop. Before entering Rust or any
C++ initialization, it also executes LDADDAL on its own aligned, zeroed stack
storage under the existing stackless fatal vectors and verifies old/new values.
No shared memory, MMIO, new SIMD state, process permission or mutable feature
mask is introduced. CPU-feature admission must cover every admitted execution CPU; the system
runtime supports SMP. This historical experiment does not restrict the runner
or the shared system composition.

The build policy bounds ALUMINOS_ARM_ISA to armv8-a or armv8-a+lse and records it.
C/C++ compilation, direct adapter compilation and the artifact descriptor must
agree. New descriptors use schema2 with arm_isa; schema1 remains baseline-only.
The authenticated freezer writes arm-isa.txt before making the frozen inputs
read-only. kernel/build.rs accepts only exact known values and emits the boot
requirement cfg. Historical inputs without that file retain their baseline.
The absolute ELF symbol __aluminos_arm_required_lse records the linked requirement;
it is not by itself proof of runtime admission. No application loader is added.

Focused checks exercise policy mismatches and effective flag overrides, including
recorded existing PCH/forwarding syntax. The positive foundation guest explicitly
sets the requirement as a diagnostic compiler cfg; it proves the actual boot
check/probe, not yet the complete feature-artifact packaging path. The identical
ELF on Cortex-A53 reaches the rejection loop with X0=0 and no kernel entry,
verified through QMP registers. TCG is used only for this unsupported-CPU test;
performance and positive development remain ARM/KVM.

References consulted (no Linux/Arm code copied):
- https://support.arm.com/documentation/ddi0487/mc/-Part-A-Arm-Architecture-Introduction-and-Overview/-Chapter-A2-A-profile-Architecture-Extensions/-A2-2-Armv8-A-architecture-extensions/-A2-2-2-The-Armv8-1-architecture-extension?lang=en
- https://documentation-service.arm.com/static/6870cb719f5181111629af04
- https://raw.githubusercontent.com/torvalds/linux/v6.17/arch/arm64/tools/sysreg

Full native browser acceptance, source/artifact provenance and an isolated
Speedometer2.0 comparison using the same allocator remain required. No general
speedup follows from instruction availability or a foundation smoke.
