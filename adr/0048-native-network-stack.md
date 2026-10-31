# ADR0048: Bounded native IPv4/TCP service

Current admission correction (2026-10-31): ordinary constructors now use actual
memory-backed ownership rather than the historical fixed TCP/DNS/session/request
quotas below. Explicit `new_bounded` constructors preserve fixed-resource policy
and regression controls. TCP local ports are reused only after Closed/explicit
abort, with monotonic connection identities. All nonzero 16-bit source ports are
available; distinct remotes may share a port, while live/TIME_WAIT exact tuples
and listener endpoints stay occupied.
HTTP metadata/body defaults have no fixed byte ceiling, and output backpressure
preserves owned buffers and terminal reservations. See the service READMEs and
executable growth/allocation/lifecycle regressions for the current contract.
All normal browser applications select absent HTTP deadline/poll policies and
absent TCP connect/inactivity timeouts; service/probe finite policies remain explicit.

Status: implemented in a standalone crate; isolated host tests and x86 freestanding
library build passed. Kernel wiring, guest networking and HTTPS are not established.
Date: 2026-10-26.

## Decision

`services/network` follows the direct typed-call, `no_std` + `alloc`,
`forbid(unsafe_code)` service pattern in interaction/filesystem. It privately wraps
smoltcp **=0.14.0**, with defaults disabled and only alloc, medium-ethernet,
proto-ipv4 and socket-tcp enabled. ARP, IPv4 routing, checksums, TCP handshake,
retransmission and stream state are provided by the real upstream stack.
No Linux service API, file descriptor, errno, POSIX interface, native protocol
service layer, architecture cfg, TLS or DNS implementation is introduced.

Primary upstream sources checked on 2026-10-26:

- [Latest release v0.14.0](https://github.com/smoltcp-rs/smoltcp/releases/tag/v0.14.0).
- [Crate docs and Rust 1.91 minimum](https://docs.rs/smoltcp/0.14.0/smoltcp/).
- [Device token contract](https://docs.rs/smoltcp/0.14.0/smoltcp/phy/trait.Device.html).
- [Interface polling](https://docs.rs/smoltcp/0.14.0/smoltcp/iface/struct.Interface.html).

The downloaded crate source was also inspected for token consumption, interface
poll loops and TCP connect/receive. Cargo.lock pins the resolved dependency graph
with registry checksums; use `--locked`. smoltcp and its transitive dependencies
are trusted third-party code, not audited by this change. Our unsafe prohibition
does not recursively audit dependency internals. Their admission to project
architecture/dependency policy remains an integration requirement.

## Stable initial API and ownership

Public types are Config, Endpoint, Connection, Error, State, WriteError, Received,
and Network. No smoltcp type escapes. Signatures:

```rust
Network::new(Config, &impl NetworkDevice, now_ms: u64) -> Result<Network, Error>
Network::connect(&mut self, Endpoint, now_ms: u64) -> Result<Connection, Error>
Network::write(&mut self, Connection, Vec<u8>) -> Result<(), WriteError>
Network::receive(&mut self, Connection) -> Result<Received, Error>
Network::state(&self, Connection) -> Result<State, Error>
Network::close(&mut self, Connection) -> Result<(), Error>
Network::poll(&mut self, &mut impl NetworkDevice, now_ms: u64) -> Result<(), Error>
```

Connection is opaque, scoped to its issuing Network, not an authority token.
Never mix handles between service instances. A closed slot may be reclaimed on
connect; its old ID then fails validation. Four simultaneous slots, 4096-byte TCP
RX and TX storage each. Local ports 49152..65535 are used once per instance;
exhaustion is explicit. This deliberately avoids ambiguous port reuse and is an
initial finite service, not a permanent unlimited connection allocator.

write consumes an owned Vec, copies it all into TCP storage or returns that exact
Vec in WriteError. Success means locally queued, not delivered. Oversized writes
return WouldBlock and must be split by the caller. Writes during establishment
or after send shutdown return Closed; state distinguishes these cases. receive
returns one owned contiguous stream chunk (at most 4096 bytes), Pending or End;
stream chunks are not message boundaries. Data already buffered may be drained
before a failure is returned. close requests FIN after queued data and requires
continued polling; TIME_WAIT retains a slot. Dropping Network is cancellation,
not a graceful wire shutdown. Abrupt peer termination is State::Failed, not a
successful connection. There is no detailed reset/timeout taxonomy yet.

Config supplies address, prefix_len, optional same-subnet gateway, random_seed
and nonzero connect_timeout_ms. The timeout also bounds upstream inactivity with
outstanding TCP work. A separate caller-time deadline bounds connections stuck
in ARP resolution. Time is monotonic milliseconds; backward or unrepresentable
time fails. No clock or scheduler is invented. The caller must poll regularly.
The actual device MAC is read at creation and checked each poll; caller must keep
using the same owned device, not substitute another device with the same MAC.

The platform must supply an actual entropy-derived seed suitable for upstream
TCP randomization. The service neither creates entropy nor asserts that the
upstream generator is a cryptographic RNG. Test seeds are deterministic fixtures
only. TLS will need its own secure randomness, trust store, certificate checks
and explicit TLS server name independent of the numeric endpoint.

## Adapter and limits

The private smoltcp Device adapter uses the actual aluminos-net NetworkDevice
contract. RX callback bytes are copied into owned Frame values. Each RX/TX queue
holds at most eight 1514-byte frames. The adapter advertises RX readiness through
`FrameSink::can_receive`; a compliant driver leaves excess completions pending
instead of consuming and dropping them. The defensive queue bound remains even
for a noncompliant producer. There is no fabricated input or peer response. Software checksums are
left enabled. Each service poll calls driver.poll with budget 16, issues at most
16 stack tokens, and attempts at most eight driver transmits. Token exhaustion
bounds upstream poll loops even with queued stream data. NetworkDevice must
honor its own bounded poll contract.

The 2026-10-29 correction replaces the original intentional staging overflow
loss: concurrent page requests exposed a roughly 1.6-second TCP retransmission
pause. RX backpressure preserves the existing memory bounds, completion budget,
DMA publication and fixed service owner. TX reclamation remains independent of
RX readiness to avoid a full RX/full TX deadlock. Focused regression and one
page-load diagnostic are recorded in
[`wait-diagnostic01/findings.json`](/home/crab/Projects/AluminOS-evidence/cleanup-2026-10-29/page-load/investigation/wait-diagnostic01/findings.json);
this is not full benchmark or final lifecycle acceptance.

A TX token reserves available CPU queue space. Driver Busy retains the exact
front frame for the next poll; it never signals peer delivery. Hard errors are
returned and the front frame remains owned. Stack bookkeeping can already have
advanced before a driver error; TCP retransmission still applies. The service
has bounded retained storage but uses ordinary allocator failure behavior, as
the adjacent services do; it does not promise fallible OOM handling. Returned
receive buffers and caller-supplied write buffers belong to the caller and are
outside the service's retained-memory bound.

## Verification evidence

All builds/tests ran on Spark2 in the isolated source snapshot
`/tmp/aluminos-network-7WlA7Ouw`, nightly-2026-10-26, at most eight jobs.
Only this crate and drivers/net were copied. No root workspace, kernel or policy
file was changed. Logs are under `services/network/evidence/`.

- `red.log`: first test run with an empty no_std service implementation failed
  to compile for missing API, exit 101; tests existed before implementation ran.
- `green.log`: four passing tests (one adapter bound test, three integration
  tests). Two independent smoltcp interfaces exchange Ethernet via a deterministic
  NetworkDevice implementation: real ARP, SYN/SYN-ACK/ACK, exact 4096 request bytes,
  exact response bytes, FIN/EOF, driver Busy, owned rejected write bytes, bounded
  capacity, timeout, stale-handle rejection, monotonic time and driver errors.
  The closed-port case obtains an actual RST from the peer stack.
- `behavioral-red.log`: corrupting emitted Ethernet bytes in the disposable
  adapter makes the handshake assertion fail (Connecting vs Connected), exit 101.
- `restored.log`: restoring the adapter makes that same test pass, exit 0.
- `x86.log`: `cargo +nightly-2026-10-26 build --locked --release
  --target x86_64-unknown-none -j8` passed. This is a freestanding library build,
  not a kernel link, boot, driver runtime or HTTPS test.

Host tests used native aarch64 Linux on Spark2 only as a test runner. No ARM
freestanding target, VM, QEMU, local build/test, extra agent or commit was run.

## Integration left to parent

The crate declares its own workspace to avoid changing the root manifest. Add a
kernel dependency on aluminos-network and reconcile workspace/lock/policy
admission explicitly. Wire the real NativeNet from ADR0046, a working allocator,
platform monotonic clock, actual entropy, regular poll scheduling and owned
connection lifecycle. Production boot/handoff authority remains unchanged.

For a later QEMU usernet integration the caller can supply 10.0.2.15/24, gateway
10.0.2.2, and endpoint 10.0.2.2:<host TLS port>. These are fixture/configuration
values only; generic service source contains no QEMU addresses. DNS remains a
future explicit service. A fixed IP with a separate TLS name can exercise host
HTTPS once TLS, trust, native wiring and real guest acceptance are implemented.
