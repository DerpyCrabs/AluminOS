# ADR 0052: Native HTTPS host harness

Status: implemented host harness; actual guest acceptance remains separate.

The x86-only `network` image selects `test-network` and the existing CPU desktop
scanout/QMP classifier. This is a native TLS service test, not Ladybird. All
previous image cases retain their v2 launch and firmware selection. `ALL` has 14
cases; default ARM runs skip network, and explicitly selecting it on ARM fails.

## Frozen launch and trust

Network uses the reviewed `board/qemu-q35/network-launch-contract.txt` v3 bytes,
`aluminos-launch-v3`, the pinned QEMU executable/ROM manifest and pristine VARS.
Only v3 appends `rdrand=on` immediately before `enforce` in the CPU argument.
The validator accepts exactly that CPU, normalizes to the old base for the
remaining closed policy, and rejects seed, replay, extra features and options.
The network device has an explicitly empty ROM and the exact reviewed libslirp
backend. Libslirp is **not host-only isolation**: this backend permits outbound
traffic; the fixture itself listens only on host `127.0.0.1:8443`.

CODE is `toolchains/firmware/evidence/artifacts/OVMF_CODE_4M.no-net.fd`, SHA256
`6e527194bc808337734b2a9aaf2664e509f0668d0a6c29790857a8c0cefc4cb4`.
`ALUMINOS_NETWORK_CODE` may select an input file. The harness copies it to an
invocation-owned frozen input, authenticates it, copies/authenticates the actual
read-only CODE used by QEMU, and records its source path/hash. The remote wrapper
copies an explicitly selected input to its isolated runner directory. A caller's
restricted snapshot need only include that artifact or provide the override;
it need not copy the entire toolchains directory. Installed v2 CODE cannot be
silently substituted. VARS and QEMU/ROM pins remain unchanged.

## Per-invocation TLS fixture and module ABI

OpenSSL creates an ephemeral ECDSA P-256 CA and P-256 server certificate with
SAN `DNS:aluminos.test`, SHA256 signatures and serverAuth usage. Python's SSL
server performs real TLS. The CA private key is never passed to the guest.
Certificates are generated before the time module. The fixture binds its own
socket before publishing readiness with its PID. Port conflicts fail; no
existing listener is adopted. Rust owns the child and kills/reaps only that child
on completion, error or unwinding. Logs remain in the invocation evidence.

The old four FAT file paths remain `kernel`, `limine.conf`, `launch-contract`,
`EFI/BOOT/BOOTX64.EFI`. Network adds exactly:

| Path | Module string | Bytes |
| --- | --- | --- |
| `boot-time` | `aluminos-time-v1` | exactly 8, little-endian u64 Unix seconds |
| `https-root.der` | `aluminos-https-root-v1` | DER CA, 1–16384 bytes |
| `https-nonce` | `aluminos-https-nonce-v1` | exactly 32 lowercase ASCII hex, no newline |

All files are read-only, the recursive FAT file list is closed (no symlinks or
special files), and final image hashes cover all seven paths. `boot-time` is
refreshed after kernel compilation, QEMU/firmware preparation and fixture
readiness, immediately before final image hashing and launch.

The guest connects to `10.0.2.2:8443` with TLS identity `aluminos.test`, sends
`GET /aluminos` with exactly `Host: aluminos.test`, verifies the supplied CA chain,
DNS identity and certificate time, and checks the entire ASCII response body:

```
AluminOS HTTPS nonce=<32 lowercase hex>\n
```

The final `\n` denotes one LF byte. This body is stable within an invocation and
unpredictable across invocations. The fixture records exactly one successful GET
and completed response; the harness rejects missing, duplicate or conflicting
server evidence. Guest serial must contain exactly once, before display-ready
and PASS:

```
AluminOS: HTTPS verified host=aluminos.test path=/aluminos nonce=<32 lowercase hex>
```

This check composes with the existing screenshot, acknowledged host QMP quit,
exit status, timeout and lifecycle checks. A serial stub alone cannot pass.

## Clock premise and precision

ADR0053 qualifies the exact boot chain's no-TSC-write premise: the pinned
QEMU deadline CPU returns virtual nanoseconds since RESET, at 1 GHz. No general
hardware clock claim is made. Guest date, DNS name and chain validation remain
enabled; no RTC or TLS-provider changes are required for this finite fixture.

The acceptance gate owns paired `Instant` monotonic and host realtime samples
at the final FAT timestamp. `S` is the realtime sample floored to Unix seconds.
The total accepted monotonic duration from that sample through **all** evidence
collection is at most 300 seconds. This includes FAT validation/hashing, process
spawn, QMP initial `-S` setup and `cont`, guest execution, shutdown, screenshot
hashing and post-run evidence verifiers. It is checked at stamping, immediately
before calling the process runner, and after completed evidence collection.
A delayed spawn/setup cannot pass merely because the runner's own timeout
started later; final acceptance rejects the total overrun.

The trusted host decodes the actual `server.pem` and `ca.pem` certificate dates
using Python SSL certificate decoding. CA PEM DER must equal the guest's
`https-root.der`. Both intervals must cover **[S, S + 303 seconds]**: 300 seconds
of total budget, one second for flooring, and a declared two-second clock
allowance. The same fixed certificate interval gate applies before launch and
at final acceptance. Future or expired certificates fail without backdating or
bypassing Rustls. The server responds with actual HTTP/1.1, explicit length and
connection close; the real-client test asserts parsed response version 11.

At each gate host realtime is compared against initial realtime plus monotonic
elapsed time; divergence above two seconds fails. Observed realtime must also
remain in the accepted interval. This preserves the operational premise of no
host realtime step, including a step that later reverses: endpoint samples
cannot prove absence of such an intervening event. It bounds uncertainty against
the actual certificates, not UTC accuracy to one second.

The network-only retained QMP transcript classifier requires exactly one `cont`
and initial RESUME (allowed before or after the cont acknowledgment), rejects
post-cont STOP, duplicate/unexpected RESUME, RESET, suspend/wakeup and migration
events. The initial stopped setup is included in the monotonic budget. Existing
display/input/text QMP classifiers are unchanged.

`clock-provenance.txt`, `clock-prelaunch.txt` and `clock-finish.txt` retain paired
realtime nanoseconds, relative monotonic start/finish/duration, actual leaf/CA
notBefore/notAfter, interval bounds, budget, allowances and acceptance result.
The initial monotonic epoch is the owned Instant, recorded as relative zero.
Rejected clock gates retain their measured result. An overrun after ordinary
serial/display checks overwrites the result with failure before returning.

## Verification

Red-first on isolated Spark-2 failed on the absent Network case/module. Focused
host Rust tests exercise identity, strict launch rejection, marker ordering,
nonce correspondence, closed FAT paths, boot-module bounds and owned child
cleanup. A retained real-client Python test verifies TLS chain/hostname success,
untrusted CA and wrong-name rejection, exact body, and port-busy failure.
Focused correction fixtures reject over-budget, future/expired leaf or CA,
forward/backward clock divergence, post-start pause and duplicate RESUME.
Red tests reproduced real HTTP/1.0 and absent clock/pause gates before the fix.
The existing display/QMP fixture tests remain in place. No new guest action,
local builds/tests, ARM target builds, QEMU runs or commits were performed for
this host-only implementation. Parent performs actual guest acceptance after
kernel integration and review.

## Sequential fixture restart correction

The first one-command network run (`spark-2:run.n6uv7vid`) stopped before
QEMU: the real-client host check left server connections in TIME_WAIT and the
subsequent fixture could not bind port 8443. Its failure remains retained.
An immediate second real-client run reproduced the same bind failure.
The server now sets SO_REUSEADDR, permitting reuse of closed connections;
it does not set SO_REUSEPORT. The existing competing-live-listener rejection
still passes, along with a new immediate restart after a real authenticated
response. Spark2 red/green logs are retained under
`target/network-harness-evidence/port-restart/`. No other process is killed or
adopted, and the per-invocation certificate/nonce authority is unchanged.

The corrected one-command run `spark-2:run.tY9hcEfe` passed host checks and
fixture startup, then QEMU rejected `-netdev user,id=net0`: the frozen deadline
binary had no compiled user network backend. It exited before QMP start and
before kernel execution. Its original result and stderr remain retained;
libslirp build integration is required before a guest networking claim.
