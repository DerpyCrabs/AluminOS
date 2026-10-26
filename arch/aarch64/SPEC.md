# AArch64 bootstrap contract

- Arm Architecture Reference Manual DDI0487, VMSAv8-64 translation table format,
  MAIR_EL1, TCR_EL1, TTBR0_EL1, TLBI and DSB/DMB ordering.
  https://developer.arm.com/documentation/ddi0487/latest/
- PSCI DEN0022, SYSTEM_OFF (32-bit function ID 0x84000008) and SMCCC calling
  convention. Conduit is selected exclusively from ACPI FADT ARM_BOOT_ARCH.
  https://developer.arm.com/documentation/den0022/latest/
- Limine protocol base revision 6: 4KiB translation granules, kernel image
  physical contiguity, reserved MAIR entries 2+, CPU state at entry.
  https://github.com/Limine-Bootloader/limine-protocol/blob/3a0526b700e356f0eac1b71a77697b3fd1c707a3/PROTOCOL.md

The early UART receives one 4KiB Device-nGnRnE page at a software-owned virtual
window, with PXN/UXN. The physical address is exclusively from validated SPCR.
Four statically retained translation pages replace TTBR0; TTBR1 and its existing
Limine mappings remain unchanged. There are no APs or concurrent map users.
This is a bootstrap mapping, not the eventual memory-attributes interface.

No speculative UART accesses are permitted: reads use volatile access followed
by DMB OSHLD; writes use DMB OSHST, volatile access, DSB OSHST. Table publication
uses DSB ISHST, register updates, ISB, TLBI VMALLE1, DSB ISH, ISB. The initial
entry checks EL1 before accessing EL1 state, then enables FP/SIMD for the Rust ABI.
EL2/VHE is unsupported here and fails by halting; the reference board disables
virtualization extensions. No claim is made about general ARM hardware yet.
