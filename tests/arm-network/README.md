# Native ARM HTTPS

`scripts/remote.sh run --target aarch64 --case network` exits **0** on Spark3 KVM,
checkout `run.U5yEUlce`, invocation `run-1793088588358519654-2248960`, guest
`aarch64-network-1793088606974560581-2248960`. QMP RESUME to acknowledged quit:
**6.497917 seconds**. No host browser, synthetic network response or screenshot
substitution is involved. This is the native networking foundation, not Ladybird.

The guest authenticates the ARM-specific v3 contract, resets/adopts the idle
modern NIC through the existing owned path and uses real owned DMA queues,
TCP, TLS certificate/name/time validation and HTTP. The server records
`GET /aluminos`, matching the guest's nonce `2db58b9050423d5a8d311453bdc9316f`.
Native KVM SMCCC TRNG supplied entropy; fresh KVM PTP supplied real Unix time
within the independently authenticated prelaunch clock window. Neither service
uses a fabricated seed or an assumed ARM counter epoch. The actual display
capture passed its raster check and was visually inspected by the parent.

Exact ARM QEMU derivative and dynamic libslirp provenance live in
`toolchains/qemu/arm-net/`: the existing narrow modern RX num_buffers fix was
applied to exact Ubuntu source. The installed source still had this demonstrated
defect; guest protocol checks were preserved. No ARM qtest pass is claimed.
The run pins the new binary, private libslirp, ARM firmware and RAMFB ROM; NIC
option ROM is explicitly empty. Original x86 binaries/contracts are unchanged.

Nine focused launch tests pass. Entropy's five protocol tests and wall clock's
six protocol tests plus ARM object compilation passed separately on Spark1;
this real guest additionally exercised both providers through TLS. Evidence,
server logs, clock checks, command, QMP, hashes and verdict are retained here;
complete source/ELF remain in the named remote checkout.

Google/DNS/general HTTP behavior, genuine browser activation and Speedometer
remain separate acceptance gates. The ARM wall-time wrapper currently retains
the existing 300-second fixture window; no longer-lived browsing claim is made.
