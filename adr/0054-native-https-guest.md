# ADR0054: Native HTTPS guest exchange

Status: implemented; actual TLS driver guest verification pending.

## Decision

`kernel/src/network_guest.rs` composes the actual native network and TLS
services with the admitted `NativeNet` device. Its boot-thread entry is:

```rust
run(host: &BootstrapHost, device: &mut NativeNet, boot: &boot_https::Config,
    route: aluminos_network::Config, endpoint: aluminos_network::Endpoint,
    wall_elapsed: impl Fn(u64) -> Option<u64>, serial: &mut impl core::fmt::Write)
    -> Result<(), Error>
```

The caller supplies routing and the numeric endpoint (the fixture uses port
8443), with actual entropy in the network configuration's seed. No QEMU routing
constants or admission proofs are invented by this module. Native device
admission, v3 launch proof, copied boot inputs and wall-clock qualification stay
with the parent integration and ADR0053. Parsing boot inputs proves format only.

TLS 1.3 uses server name `aluminos.test`, the copied trusted DER root, and the
static TLS runtime's safe `arch::entropy::fill` callback. RDRAND failure fails
the exchange; there is no fixed-seed or timestamp entropy fallback. A static
atomic time provider returns None before initialization and after cleanup.
Immediately before each TLS advance, the qualified caller maps Host nanoseconds
to elapsed time since the host wall-clock anchor, and `boot.unix_seconds`
produces the certificate-validation time. Missing qualification fails closed.
No unsafe Host Send/Sync implementation is added.

The TLS plaintext request is HTTP/1.1 `GET /aluminos` with `Host: aluminos.test`
(without a port). Only a 200 response with a single Content-Length matching the
exact `AluminOS HTTPS nonce=<32lowerhex>\n` body succeeds. The bounded incremental
parser rejects transfer encoding, duplicate lengths, informational responses,
folded headers, malformed framing, oversized headers and unexpected body bytes.
It handles headers/body across arbitrary plaintext deliveries. Completion uses
authenticated Content-Length framing, not transport EOF or close_notify; this
one-shot exercise does not wait for graceful connection shutdown.

Ciphertext remains owned by the outer guest loop, outside the native protocol
bus. Writes to TCP are at most 4096 bytes. WouldBlock puts the exact allocation
back at the queue head; it never re-encrypts plaintext or regenerates TLS records.
The network service retains driver frames through Busy. Incoming TCP bytes pass
to TLS intact; TLS owns partial records. Receiving pauses while outbound
ciphertext is pending, bounding retained output. The queue also has a hard bound.

All allocation, destruction, TLS and network service calls run under a real
Host disable_interrupts/restore_interrupts RAII guard following `text_guest`.
The owned session additionally guards destruction on every exit path. Firmware
dispatch and the 50-microsecond poll stall happen outside that guard. A
60-second monotonic deadline and finite poll count bound the exchange.

Only validated completion emits:

```text
AluminOS: HTTPS verified host=aluminos.test path=/aluminos nonce=<nonce>
```

Optional progress lines use the NET namespace. The caller owns DISPLAY PASS.

## Verification boundary

`tests/https-guest` is an isolated pure-helper test crate with fragmentation,
HTTP rejection and retained-backpressure coverage. Mutation-red checks reject
status, body-validation and retry-loss regressions before a restored green run
on Spark 2/3, capped at eight jobs. These tests are not a simulated guest success.
Parent integration owns x86 retained-entry compilation, source review, qualified
clock/launch policy and the actual TLS-driver guest run. No claim of guest
success follows from helper tests or compilation.

## First real device-path failures

The libslirp-enabled x86 run `spark-2:run.KMBbFQoI` booted and initialized the
native device, then returned Network before authentication. A diagnostic
derivative `run.Vw2FOBzI` identified `poll: Device(Protocol)`. The next derivative
`run.wCw0oR8W`, invocation `run-1793046766250682947-2989410`, guest
`x86_64-network-1793046783552387724-2989410`, captured `[5, 0, 0]`: receive-header
stage, flags/gso zero, and num_buffers zero. The driver still requires the
specified count of one. All three guest failures remain failures; no TLS request
or authenticated response is claimed. ADR0057 tracks the emulator correction.

These runs also retained an aggregate host-test failure: a stale fixture required
the v2 and v3 QEMU binary hashes to match. The corrected fixture independently
compares each contract against its own dependency pin while retaining shared
firmware/VARS/ROM checks. Its separate seven-test correction pass is retained at
`target/network-harness-evidence/pin-selection/aluminos-network-pin-green.log`;
it does not retroactively change those aggregate results.

The NET diagnostic records preserve the underlying network operation/error and
bounded scalar driver observations. They expose no DMA pointer or authority,
and do not change acceptance, reset, quarantine or descriptor checks.

## Corrected actual HTTPS run

The stable derivative `spark-2:network-header-fixed.1962TSZc` ran
`cargo xtask test --target x86_64 --case network` and exited zero. Invocation
`run-1793047167033349157-3077434`, guest
`x86_64-network-1793047184765844537-3077434` retain the exact source, image,
QEMU/firmware and TLS fixture identities. The snapshot includes the reviewed
6ad09891 emulator correction and pin-test correction, excluding unfinished
personality adapter and TCB owner work.

Both serial and the actual host server record nonce
`7731816318175ac2123746ce2c053e8a`; the client authenticates before queuing GET,
then validates the exact body. Host checks pass, the screenshot is checked,
host QMP quit is acknowledged, exit is zero, and no timeout is reported.
Final certificate/clock acceptance covers all evidence at 40.238266196 seconds,
within the 300-second budget. Parent viewed the actual QMP capture: the expected
two panels survive. This is native TCP/TLS, not Ladybird or rendered HTTP content.

Local logs and the unmodified PPM plus lossless PNG conversion are under
`target/remote-evidence/spark-2/network-header-fixed.1962TSZc/`.
Independent scoped runtime acceptance remains a separate audit.
