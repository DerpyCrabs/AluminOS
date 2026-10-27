# Native HTTPS x86 integration source review — 2026-10-26

Disposition: **two concrete blockers remain before first-guest acceptance: HTTP response-version mismatch and an unenforced finite wall-time acceptance window.** The native ownership/protocol wiring is otherwise source-approved within the exact v3 fixture scope below. This is not native Ladybird HTTPS completion, guest acceptance, or general trusted-time approval. Existing stored text-guest acceptance is unchanged and was not rerun.

Only this audit was written. No tests, builds, policy checker, VM, agents or source edits were performed. Inspection used current source, prior audits, retained link/disassembly records, hashes and the existing comment/literal masking function for exact unsafe-token counting. No remote command was needed.

## Blockers

### HTTPS-1: real Python response is HTTP/1.0; guest requires HTTP/1.1

`xtask/https_fixture.py::serve::Handler` inherits `BaseHTTPRequestHandler` without setting `protocol_version`. The installed Python standard-library source sets that property to `HTTP/1.0`, and `send_response_only` uses it in the status line. `kernel/src/network_guest.rs::Response::validate_headers` requires `HTTP/1.1 200 `. Therefore a successful real TLS handshake and nonce response still produce `Error::Http`; the completion marker cannot be emitted.

Minimal correction: set the fixture handler's response protocol to HTTP/1.1, preserving its explicit Content-Length and Connection: close. Keep the guest parser strict. Current pure-helper response fixtures already hardcode HTTP/1.1; `xtask/test_https_fixture.py` checks the real response body without asserting its status-line version, so those separate checks miss the integration mismatch. Parent should add that real-fixture assertion when correcting the handler. This reviewer did not run it.

### HTTPS-2: the guest's 300-second cap does not bound timestamp staleness

`board/qemu-q35/network.rs::elapsed_ns` accepts absolute runtime nanoseconds up to 300 seconds. Under ADR0053's exact no-TSC-write boot chain, this correctly includes firmware/bootloader time. It does not include elapsed host time between the final stamp in `xtask/src/main.rs` and counted execution: closed-FAT checking, hashing, manifest output, process initialization, and the initial QMP `-S`/`cont` interval. The runner's timeout starts after spawn. There is currently no measured/accepted bound on the omitted interval and no host certificate-window acceptance check. Fresh one-day certificates alone cannot exclude a stale launch or expiry boundary.

This is a finite-fixture acceptance blocker, not a demand for an RTC implementation or one-second accuracy. A concrete sufficient minimal gate is:

1. At the final stamp, retain a paired host monotonic start and host realtime sample, plus the actual leaf certificate's parsed notBefore/notAfter. Choose and record a finite total host budget, for example 300 seconds from this stamp through completed evidence collection. Include hashing and QMP setup in that budget; reject an over-budget result even if guest serial says success. Reject before spawn too when already over budget.
2. Require the actual fixture certificate validity interval to cover the whole possible guest/host validation window: the floored stamp `S` through `S + budget + rounding/declared clock-error allowance`. Check before launch and at acceptance. Conservatively include the fixture CA dates as well. Reject an old certificate or regenerate the invocation; do not backdate the guest or disable Rustls date checking. Since TSC starts at reset and subsequent pauses/steps are excluded, all relevant guest validation times and actual host validation times then lie in that accepted interval.
3. Retain paired host finish samples and reject realtime/monotonic divergence beyond a stated small allowance. Preserve the operational no-host-clock-step premise; endpoint samples do not prove absence of a step that later reverses. Preserve no reset/pause/migration. QMP currently rejects RESET but ignores STOP events; for the network acceptance gate, reject a post-start STOP/unexpected resume rather than silently treating paused time as wall time. The initial `-S` startup belongs in the measured launch budget, not a forbidden mid-run pause.

This bounds the uncertainty against the actual certificate interval without pretending the guest clock is accurate to one second. An equivalent measured launch-delay bound plus validity margin is acceptable. Keep chain, DNS name and certificate-date verification in the guest enabled. ADR0053 already supplies the qualified boot-chain premise; no repeat firmware writer audit is requested.

## Reviewed integration and preserved authority

- `main` captures `boot_launch::Verified` before takeover/memory reuse. Network selects the exact q35 v3 contract; capture requires one matching v3 marker and one each of time/root/nonce. Time is exactly eight little-endian bytes in range, root is owned and 1–16384 bytes, nonce is owned and exactly 32 lowercase ASCII hex. No boot module borrow survives in Config. The private network proof is minted only on the network feature path after successful v3 capture. v2 cannot mint it; v3 retains the input handoff premise needed for the desktop probe.
- `acpi_guest` retains the real Host, interpreter and ACPI owners, selects the actual 1af4:1041 inventory function, rejects duplicate/missing NICs, and calls `claim_network` with the distinct proof. It then initializes NativeNet from the real Device/Frames/interpreter. No stack-lifetime cast or fabricated numeric Domain is introduced. Closest working input/text/shared-transport paths and their earlier audits were inspected.
- Initial status zero, bounded observed reset, token-bound reset receipt and BME-clear sequencing remain in the reviewed handoff/Host path. Shared prepare checks Host identity, retains the authentic Device and Domain, and checks MSI/MSI-X before decode. Domain still binds the exact Device and owns BME authority and DMA buffers. No protocol success substitutes for admission.
- The closed runner requires the exact modern NIC with empty `romfile`, `-nic none`, one `user,id=net0` backend and exact v3 RDRAND CPU string. Other images keep their existing CPU/contracts/firmware. Network is x86-only in case routing. The custom CODE pin is `6e527194bc808337734b2a9aaf2664e509f0668d0a6c29790857a8c0cefc4cb4`, consistent across contract, dependencies and firmware pins. Frozen input and actual CODE are checked; pristine VARS, Limine, QEMU and ROM identities remain pinned. The seven-file recursive closed FAT includes exactly the four old paths plus three TLS inputs; there are four boot modules total. Libslirp is correctly described as host-and-outbound networking, not host-only isolation.
- `network_guest::run` uses actual Network/TCP, actual TLS Client, copied root, `aluminos.test`, and actual NativeNet. Routing seed and TLS randomness both use the safe RDRAND callback, with CPUID gate, bounded retries and failure propagation; there is no deterministic fallback. Static AtomicU64 TimeSource avoids inventing Host Send/Sync, is initialized before TLS construction/advance and cleared on exit. It is safe for this sole boot-thread use, conditional on the time gate above.
- Protocol allocations and destruction are IRQ-masked, including partial construction failures and Owned session cleanup on timeout/dispatch failure/success. Actual Host dispatch and polling stall occur outside the mask. NativeNet also masks its own callbacks. The reviewed TLS-1 correction remains present: retained ciphertext input is supplied to the Rustls dispatcher on write/close too.
- Outgoing TLS bytes are queued in order and chunked to 4096 bytes. WouldBlock restores the same rejected allocation at the head; it does not re-encrypt plaintext. Incoming progress waits while output is pending, and queue size is bounded. Real network service retains unsent frames. Errors abort rather than fabricate progress.
- HTTP success requires authenticated 200 plaintext, one exact Content-Length, and the entire exact nonce body. Truncation, duplicate length, transfer encoding and wrong bytes fail. Completion is by authenticated length framing, not raw TCP EOF; waiting for close_notify is unnecessary for this one-shot response. The sole HTTPS success marker follows complete parsing and session cleanup, before display-ready/PASS. Host classification additionally requires the exact real fixture GET/response log and the existing display/QMP lifecycle evidence.

## Root configuration and retained build evidence

Root workspace and lock include native network/TLS, pinned smoltcp 0.14.0 and Rustls 0.23.46. TLS remains custom-provider/no-default-features; root x86 target flags carry poly1305/chacha20 software and curve25519 serial backend cfgs, while SHA-256 retains force-soft. The kernel-only locked release command avoids treating host test feature unification as guest configuration. The final parent addition of network/TLS and isolated boot-https/https-guest host checks does not change guest authority or protocol behavior.

Read the retained `target/remote-evidence/spark-2/network-integration.OIpcUc/full-link.log`: successful optimized release link in 5.50 seconds. Its three source hashes in `full-link-hashes.txt` match current main, network_guest and boot_launch. The saved main disassembly calls actual native network run and entropy fill; run prologue retains real Host calls. Saved frame allocations are main `0x36000 + 0x1e8` plus pushes and network run `0x8000 + 0x3f8` plus pushes, consistent with the retained 1 MiB stack, but not a full static call-chain bound. These are inspected author-produced records, not a reviewer rebuild or proof of guest execution. No guest has run in this review.

## Exact unsafe ceilings

Counts mask comments/literals and include attributes, extern blocks and all cfg branches, matching repository policy semantics. No spare allowance is approved.

| File | Exact unsafe tokens |
| --- | ---: |
| kernel/src/main.rs | 30 |
| kernel/src/acpi_guest.rs | 5 |
| kernel/src/boot_launch.rs | 2 |
| kernel/src/boot_https.rs | 0 |
| kernel/src/network_guest.rs | 0 |
| board/qemu-q35/mod.rs | 3 |
| board/qemu-q35/network.rs | 0 |
| arch/x86_64/mod.rs | 6 |
| arch/x86_64/entropy.rs | 1 |
| xtask/src/main.rs | 0 |
| xtask/src/network.rs | 0 |
| xtask/src/launch.rs | 0 |
| xtask/src/lib.rs | 0 |
| xtask/src/memory_probe.rs | 0 |
| xtask/src/qmp.rs | 0 |
| xtask/tests/network.rs | 0 |
| tests/https-guest/src/lib.rs | 0 |

acpi_guest is **five, not four**: two unsafe function declarations and three unsafe blocks (install_host body, its call, start's remaining body). All were inspected; retained ownership and the existing unsafe entry contract justify them. Main remains 30. At inspection, the five zero-count new files reported by parent lacked registrations; add exactly zero, with no count increases. Python fixture code has no Rust unsafe ceiling. Policy PASS is not claimed here.

## Handoff

Correct HTTPS-1 and implement/document HTTPS-2's finite acceptance gate before counting a first guest as accepted. The rest of this scoped integration is conditionally source-approved for that x86 attempt. Retain actual guest serial, fixture evidence and ordinary display/QMP artifacts; compilation, helper tests and a marker alone are insufficient. Native Ladybird HTTPS remains an open, separate goal.

Reviewed principal SHA256 anchors:

```text
468edb9bdbb81f8fb162ffc9519d6ccf56443cd78b0ecacaee1877f8855afb7e  kernel/src/main.rs
5a79b281c823ee0c72be80d1d16d7b696d38cc6d363f5332231c4377d87d886e  kernel/src/acpi_guest.rs
2cc36653d06eff8ea350c234f8115f357133b79bca7049cb67d43e5bedff92f7  kernel/src/boot_launch.rs
26febf5e1eaba1597003aa905bcae24e80b26de50d853aa67841404ba6d82170  kernel/src/network_guest.rs
a2b2119f82553e5a4625e3e1739e98fdd45176885a72f3ccb634e8ca3496145e  board/qemu-q35/network.rs
f350cc73b8dd1415b8ab1de8003e052e1a6f8da10e83cc9c91e6800459ef0119  xtask/src/network.rs
```
