# HTTPS fixture corrections — 2026-10-26

The parent reviewed the two agent-authored host corrections, without changing
them or rerunning their tests. HTTPS-1 and HTTPS-2 from the first integration
review are resolved for the finite v3 fixture. First guest execution remains
required; no Ladybird or general wall-clock acceptance follows.

`xtask/https_fixture.py` now explicitly emits HTTP/1.1; the real TLS client
regression asserts version 11. The retained version-10 failure and corrected
real-client pass establish sensitivity, unlike a synthetic response alone.

`network::ClockWindow` retains paired monotonic/realtime samples from the final
stamp. `validate_clock_window` rejects duration over 300 seconds, more than two
seconds divergence, and leaf or CA dates not covering [S,S+303]. Actual dates
are decoded from the fixture's certificates and CA PEM is compared with the
actual DER trust module. Main checks at stamp, immediately before spawn, and
again after all evidence collection; a final rejection overwrites the result
and returns failure. Thus pre-spawn hashing/setup is included. No one-second
accuracy is claimed. No host clock step that later reverses remains an explicit
operational premise, not something endpoint samples prove.

The network-only QMP transcript verifier requires the sent cont and its response,
one initial RESUME, and rejects post-cont STOP, reset/migration and subsequent
RESUME. Existing display classification independently requires completed capture,
acknowledged quit and clean process termination. Other image classifiers are
unchanged. Initial paused startup is included in the measured host budget.

Together with ADR0053's qualified no-TSC-write boot chain and the board's finite
TSC cap, the actual fixture certificate window covers both guest validation time
and measured host validation time. Guest chain/name/date checks remain enabled;
no date backdating or insecure verifier was added.

Inspected saved correction-red-python/red-rust, correction-green and
correction-qmp-final logs under target/network-harness-evidence. Four main,
four network and the real TLS client test passed, followed by the focused late
RESUME regression. No new unsafe sites; approved ceilings remain unchanged.
