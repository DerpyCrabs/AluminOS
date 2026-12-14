# Intel GGTT/PPGTT & GuC CTB Integration (`intel_mem`)

Standalone freestanding DerpL 0.26.0 package (`derpl/intel_mem`) exposing 13 C ABI functions (`im_va_*` for GGTT/PPGTT VA range leases and `im_ct_*` for GuC CTB TX/RX ring & fence lifecycle). Zero production `trust(...)` blocks.

## Coordinator Wiring

1. Add `"intel_mem"` to `DERPL_CRATES` in `kernel/build.rs`.
2. Include `concat!(env!("OUT_DIR"), "/intel_mem_ffi.rs")` in `kernel/src/derpl_bridge.rs` and expose safe `im_va_*` and `im_ct_*` wrappers (0 `unsafe`).
3. Lock hierarchy: `va.derp` uses `LockLevel <= 3`, `ctb.derp` uses `LockLevel <= 2`. Neither calls back into Rust or performs MMIO under lock.
4. Call `im_va_open(vm, epoch, limit)` when initializing GGTT (`vm = 0`) or a client PPGTT (`vm = 1..`), `im_va_claim` before publishing PTEs, `im_va_release(v, fenced)` / `im_va_drain_owner` only after hardware TLB/context retirement, and `im_va_stop` + `im_va_drain` on teardown.
5. Call `im_ct_open` on GuC CTB setup, `im_ct_send` + `im_ct_word` to emit packet words without wrap collisions, `im_ct_receive` / `im_ct_poll` for H2G/G2H fence retirement, and `im_ct_stop` + `im_ct_drain` on GuC reset.

## Verification

- `derp fmt --check *.derp compile_fail/*.derp` — passed.
- `derp check .` — passed.
- `derp verify . --freestanding --no-alloc` — **478 VCs proven by Z3 across 37 functions**.
- `derp test . --sanitize` — 6/6 passed (`ggtt_boot_and_scanout`, `ppgtt_holes_and_receipts`, `same_address_race`, `small_ring_oracle`, `padded_queue`, `bounded_fences_and_reset`).
- `derp miri --test . --schedule-seed {1,7,42}` — 6/6 passed per seed.
- Compile-fail fixtures (`double_move`, `drop`, `inversion`, `recursive_rank`) rejected with expected diagnostics.
- Freestanding `x86_64-unknown-none-elf --no-sse` and `aarch64-unknown-none-elf` archives + `no_std` Rust FFI bindings compile cleanly (`-D warnings`).
- Physical Intel MTL hardware verification remains pending attached ThinkPad hardware (currently unavailable).
