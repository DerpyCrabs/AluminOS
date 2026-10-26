# x86-64 bootstrap contract

- Intel SDM volume 2, IN/OUT and HLT; volume 3, I/O ordering and processor state.
  https://www.intel.com/content/www/us/en/developer/articles/technical/intel-sdm.html
- Limine protocol base revision 6 x86-64 entry state: System V ABI without
  FP/SIMD, red zone disabled by the freestanding Rust target and C compiler.
  https://github.com/Limine-Bootloader/limine-protocol/blob/3a0526b700e356f0eac1b71a77697b3fd1c707a3/PROTOCOL.md

The UART port range comes from SPCR; architectural instructions stay here. The
assembly blocks intentionally retain compiler memory effects (no `nomem`) for
port accesses. The QEMU exit port is selected by the board, not this module.
No page mappings, interrupts, timers, or SMP interfaces are implemented here yet.

Limine enters with System V callee stack shape (RSP modulo 16 equals 8).
The assembly trampoline aligns RSP before CALL and checks the actual callee
entry congruence before tail-jumping into Rust. The guest's boot result fails
if that check is false; it is not inferred from a compiler's prologue.
