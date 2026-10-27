# Native HTTPS runtime acceptance — 2026-10-26

Disposition: **Accepted for the retained finite x86_64 networking tranche. No
consequential blocker found.** The parent may mark this tranche accepted. This is
one authenticated native HTTPS exchange under the closed v3 launch and clock
premises, not approval of the current working tree, browser integration, a general
network service, performance, ARM/M1, or unfinished personality/runtime and TCB
ownership work.

Only this audit was written. No builds, tests, VMs, agents or commits were run.
Review used retained logs, direct read-only Spark2 source/ELF inspection, hashes,
certificate decoding, archived inventory comparisons and the existing display PNG.
The command's exit 0 and parent session 66054 are supplied execution provenance;
the independently inspected retained host result is `Ok(())`.

## Exact scope and reference convention

`R/` below is the remote directory on SSH host `spark-2`:
`/home/crab/Projects/AluminOS-runs/network-header-fixed.1962TSZc/target/xtask/logs/run-1793047167033349157-3077434/`.
`S/` means `R/source/`; all source line references below refer to those frozen
bytes, **not** similarly named files in the evolving local checkout.
`G/` means `R/x86_64-network-1793047184765844537-3077434/`.
The local retained log counterpart is
`target/remote-evidence/spark-2/network-header-fixed.1962TSZc/logs/`, with
`full-command.log` immediately above it. Source/build remain remote.

Both local and remote invocation/guest source manifests hash to
`7f72d443aa6b3152ff23148964fcbb7180e636cfb856abbc9975f39b59fb449a`.
Independently hashed all 2,817 manifest-listed remote source files: no mismatch.
This checks listed contents, not a new reproducible-build proof or hostile-host
attestation. Independently hashed the actual retained
`R/build/x86_64/network/fat/kernel`:
`6a4666578fd246de26e42f29dc7c52bc09083227a83411fd1570ea7807c99464`.
It matches `G/image.sha256:1`; the other six retained FAT inputs also match
`G/image.sha256:2-7`. `R/provenance.txt:37-39` records the running xtask hash
`b695e605da0ce98e55573489b0de1513964bd9f8b480948657a01bbcb2eafeb0`
and this manifest. These identities bind this review to the stable derivative.

## Runtime result and false-pass exclusion

The retained command is `cargo xtask test --target x86_64 --case network`.
`R/host-result.txt:1` is `Ok(())`; `G/result.txt:1-9` records Network/Pass,
exit `Some(0)`, no timeout, checked screenshot, acknowledged host quit and
`Ok(Pass)`. Exit 0 is the completed host-QMP lifecycle, not a claimed guest
debug-exit instruction. `G/serial.log:64-68` records connection, authenticated
request, exact HTTPS verification, display readiness and TEST PASS.
`G/https/requests.log:1-2` records the matching real server GET and response 200.
The exact nonce in both is `7731816318175ac2123746ce2c053e8a`.

The marker cannot follow mere TCP connection in the inspected source:

- `S/kernel/src/main.rs:528-540` invokes the native network path and exits failure
  on an error before the display/TEST PASS path at lines 541-546.
- `S/kernel/src/network_guest.rs:176-193,206-241,248-252` constructs the real
  Network and TLS client, receives TCP bytes into TLS, feeds only returned
  plaintext to the response parser, encrypts the request after Connected, and
  emits success only after requested plus complete response. Lines 25-81 require
  HTTP/1.1 200, bounded headers, exact content length and every nonce-body byte;
  lines 89-109 preserve queued ciphertext through backpressure.
- `S/kernel/src/net_device.rs:21-33,44-60` prepares the admitted native PCI/DMA
  backend and delegates transmit/poll to the virtio driver.
  `S/services/network/src/lib.rs:266-286` moves received frames through smoltcp
  and transmits its queued frames through that device. The launch at
  `G/command.txt:1` has the modern virtio NIC and real user/libslirp backend.
- Read-only ELF disassembly of native `run` at `ffffffff80006c40` confirms calls
  to Network connect (`...7396`), TLS Client new (`...764a`), smoltcp dispatch
  (`...8308`, `...8df9`), Network receive (`...97e1`), TLS advance (`...98d5`),
  Response feed (`...9989`) and TLS write (`...9a05`). Symbol inspection also
  finds WebPkiServerVerifier::verify_server_cert at `ffffffff800bb420`.
  This is corroboration of compiled call paths, not exhaustive binary analysis.
- `S/xtask/https_fixture.py:34-72` is a real Python SSL socket server on
  127.0.0.1:8443, with the request log preceding response and the 200 log following
  body flush. `S/xtask/src/main.rs:483-488` additionally gates the verdict on
  QMP continuity and exact guest/server nonce evidence.

Together these establish genuine guest packet transport and authenticated TLS
application data within the trusted runner premise. No packet capture was
retained or needed to infer this path; logs alone would not prove it against a
malicious host. Completion does not establish graceful TLS close or arbitrary
HTTP behavior.

## Trust, entropy and time

`S/kernel/src/boot_launch.rs:15-36` checks unique modules and exact v3 contract,
then copies time/root/nonce through the bounded parser. The marker is a trusted
closed-boot declaration, not a cryptographic signature or secure-boot claim.
`S/services/tls/src/lib.rs:87-113` uses the supplied roots and DNS name with
Rustls's verifier, TLS 1.3 only, no resumption or early data. Native setup supplies
`aluminos.test` and the boot root (`network_guest.rs:189-191`); certificate checks
are not bypassed. The TLS-1 R2 retained-input correction remains present.

Independently decoded the retained leaf: SAN `DNS:aluminos.test`, issuer AluminOS
invocation CA, validity 2026-10-26 20:39:44 through October 27 20:39:44 UTC.
CA validity extends to October 28 20:39:44 UTC. CA PEM converts exactly to the
guest DER. DER and nonce hashes match `G/image.sha256:6-7`. This review relies on
the actual TLS verifier for signature/chain validation; decoding alone is not a
signature verification test.

`S/kernel/src/network_guest.rs:138-146` routes TLS entropy to the architecture
source; `S/arch/x86_64/entropy.rs:18-71` gates RDRAND on CPUID and carry, bounds
retries and fails with cleared output, without a deterministic fallback. The
actual launch enables RDRAND and has no seed/replay option. This preserves the
prior trusted nondeterministic QEMU/host entropy premise; a successful handshake
does not measure entropy quality.

The runtime refreshes certificate time before TLS advance
(`network_guest.rs:225-228`). `S/board/qemu-q35/network.rs:15-16` bounds the
qualified reset-relative interval to 300 seconds. `G/clock-finish.txt:1-18`
records 40.238266196 seconds from stamp through complete evidence, with accepted
realtime/monotonic divergence. The entire uncertainty window
`[1793047184,1793047487]` lies within both actual certificate intervals.
Stamp and prelaunch checks also pass. `S/xtask/src/main.rs:383-417,584-589`
includes prelaunch image hashing in the budget and makes a final clock rejection
fail the command even after guest success.

`G/qmp.jsonl:4-6` has cont, initial RESUME and acknowledgement; lines 9-13 have
acknowledged screendump and host quit. No subsequent pause/reset/migration or
RESUME appears. RTC_CHANGE events are not TSC rewrites. Acceptance retains
ADR0053's qualified firmware/Limine no-TSC-write chain and no intervening host
clock step, including a step later reversed. It does not establish one-second
wall-clock accuracy, arbitrary certificate-boundary safety, or long-lived time.

## QEMU correction and retained failures

Independently hashed the retained run-local QEMU to
`6ad09891e964cef55a10db8b86f238d6f3162bb84010bcf9f752b75d20985147`.
Decoded `toolchains/qemu/net-header/evidence/inventories.tar.gz`: old/new each
have 75,018 entries and differ only at `hw/net/virtio-net.c`, both before and
after build. Each source before/after pair and each original/diagnostic failure
inventory pair is unchanged. Thus no CPU/TSC source change is hidden in this
correction. This is inventory/source evidence under the existing build trust.

`toolchains/qemu/net-header/0004-modern-rx-num-buffers.patch:15-24` adds VERSION_1
to the existing count-field capture condition; it does not relax the guest
driver. The prior QEMU header source review supplies the bounded writeback and
one-buffer reasoning. Retained `evidence/qtest-red.log:1-5` has two modern
non-mergeable failures with poisoned count 0xa5a5 and passing merged/legacy
controls; `qtest-green.log:1-5` has all four passing with count one in the modern
cases. These are author-run actual-emulator qtests, not reviewer reruns.

Earlier failures are not successes or erased evidence: the supplied history
identifies run.n6uv7vid (port, before boot), run.tY9hcEfe (no libslirp, before
boot), run.KMBbFQoI (Network), run.Vw2FOBzI (poll Device Protocol), and
run.wCw0oR8W (diagnostic [5,0,0]). The last three also encountered the stale
v2=v3 binary assertion. The separate seven-test correction is supporting parent
history, not a new reviewer-run result; this acceptance rests on the latest
complete green command and frozen evidence, not reinterpretation of those runs.

## Display and acceptance limit

`G/display-check.txt:1` reports seven exact RGB samples at 1024x768. I viewed
the retained converted `display.png`: two overlapping light panels with blue
and green headers on a dark background. There is no browser or HTTPS text UI.
The HTTPS result is a serial/server-protocol acceptance. Prior native TLS R2,
HTTPS integration R2, fixture restart, QEMU slirp and header source reviews
retain their finite trust qualifications. No broader acceptance is implied.
