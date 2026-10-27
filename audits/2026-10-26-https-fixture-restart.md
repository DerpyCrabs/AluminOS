# HTTPS fixture restart source review — 2026-10-26

Disposition: **No consequential blocker found in the narrow restart correction.**
Source approval covers enabling `Server.allow_reuse_address` and the immediate
restart regression. It is not native HTTPS runtime acceptance. The parent-owned
one-command run `run.tY9hcEfe` remains outside this review; it was neither inspected
nor duplicated.

Reviewed `xtask/https_fixture.py`, `xtask/test_https_fixture.py`, the adjacent Rust
fixture ownership/readiness code and host-check call, ADR0052's restart appendix,
the retained port-restart logs, and the integration/TLS R2 approvals. Only this
audit was written. No tests, builds, VMs, agents or commits were run. Both Python
files are currently untracked, so Git does not provide a historical patch proving
the stated False-to-True-only production delta; approval is of the inspected
current source within the supplied correction scope.

## Socket, security and lifecycle premise

The fixture still binds its own IPv4 socket at `127.0.0.1:8443`. In the inspected
local Python 3.14 standard library, `TCPServer.server_bind` applies SO_REUSEADDR
before bind when `allow_reuse_address` is true; `HTTPServer.allow_reuse_port` is
false, so this subclass does not enable SO_REUSEPORT. Construction binds and
listens before the fixture writes readiness. On the Linux runner premise,
SO_REUSEADDR permits sequential reuse across eligible TIME_WAIT connections; it
does not authorize sharing an already listening socket at this endpoint. This
does not promise immediate recovery from residual connections created by the old
non-reuse server or arbitrary competing applications.

There is no listener adoption, broad process cleanup, or weakening of TLS identity.
Certificate generation, per-invocation CA/nonce, hostname, exact response body,
loopback address and TLS settings are unchanged by the reuse setting. Rust still
rejects a previously used readiness directory, checks its owned child's exit and
PID-bearing readiness, and kills/reaps only that child on drop. Bind failure
precedes readiness. No new lifecycle or authority bypass was found.

## Regression and retained evidence

The existing real-client test first keeps the original fixture listening while
starting a second fixture with separately prepared credentials. It requires that
the competitor exit unsuccessfully without publishing readiness. It also retains
untrusted-CA and wrong-host rejection, authenticated HTTP/1.1 success, exact nonce
body and exact request/response log checks.

The added sequence terminates and waits for the first owned child after that real
response, removes its old readiness file, and immediately starts another server.
It requires fresh readiness within five seconds while checking for premature
exit, then terminates and reaps the restarted child in `finally`. This exercises
the relevant rebind boundary without a deliberate TIME_WAIT drain delay. Reusing
the test's certificate directory does not weaken the port-restart assertion;
production invocations continue to prepare their own credentials. The restart
assertion covers bind/listen readiness, not a second authenticated exchange, and
the test does not directly measure TCP state or force which endpoint closes first.

`target/network-harness-evidence/port-restart/aluminos-https-port-red.log` records
the initial child exiting with status 1 before readiness on the reported immediate
second run (one test, failure). It does not itself retain socket-state evidence or
the child's bind-error stderr, so TIME_WAIT causation is supported by the supplied
incident account and socket lifecycle, not independently proved by that log.
`aluminos-https-port-green.log` records one successful test. These are retained
parent-run records, not reviewer-executed verification or cryptographic binding
of runner bytes to current source. Their limits do not obstruct this narrow
source approval. Earlier integration and TLS R2 scope boundaries remain intact.

Reviewed SHA-256 anchors:

```text
00155a8230d7a046b645c8c0763052d9046fff90b9515e6a3980711f2f5e1584  xtask/https_fixture.py
b73b5bbb8d71061366765032bf7dabfa50a2e1c1b5e90fe78f9e9d42726188ec  xtask/test_https_fixture.py
```
