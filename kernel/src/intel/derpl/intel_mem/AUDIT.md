# Intel GGTT/PPGTT & GuC CTB Ownership Audit

Source review of `kernel/src/intel/intel_ggtt.rs`, `kernel/src/intel/intel_memory.rs`, and `kernel/src/intel/intel_guc.rs`.

## Findings

1. **GGTT/PPGTT range leases lack unified hardware-fence gating.** `ScanoutSlots` in `intel_ggtt.rs` tracks 16 MiB scanout slots in a bitmask independently of general GGTT/PPGTT mappings, and callers must remember to fence display scanout and TLB invalidation before clearing bits. `im_va_claim` / `im_va_release(v, fenced)` enforce linear range leases that cannot be recycled before hardware retirement is confirmed.
2. **16-bit GuC CTB fence wraparound risk under burst traffic.** CTB H2G actions use 16-bit fence tags; without explicit live-fence tracking in `im_ct_send`/`im_ct_receive`, a long-running in-flight action could collide with a newly issued fence after 65,536 submissions. `intel_mem` tracks live fences and rejects colliding issuance until retirement or reset.
3. **CTB ring wrap padding & doorbell ordering.** Padded H2G packets near ring end require atomic space checks across the padding + payload words before updating the descriptor tail; `im_ct_send` + `im_ct_word` verify contiguous ring reservation and exact wrap indices via Z3.
4. **Teardown drain on GuC reset.** Unacknowledged in-flight H2G commands must be drained explicitly (`im_ct_stop` + `im_ct_drain`) before reopening the CTB epoch so stale replies cannot retire new commands.
