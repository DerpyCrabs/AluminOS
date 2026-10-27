# Queued owned HTTPS admission

Spark3 retained run `/home/crab/Projects/AluminOS-runs/origin-parser-tests`.
Full `cargo test --manifest-path services/http/Cargo.toml -j8` passed:
15 client tests and 7 codec tests. Final additional preacceptance-invalid-input
assertions passed in the focused three queued tests. Logs and source SHA256s
are retained here.

`Manager::start_queued_resolving` accepts at most 32 owned requests in total;
only four live DNS/TCP transports exist. Excess requests own their validated HTTP
wire bytes/TLS client in FIFO storage without a network socket. Stable IDs,
deadlines, and poll budgets start when accepted. Waiting consumes those budgets;
promotion never resets them. Cancellation, shutdown, time reversal and device
failure return one terminal event per accepted request. Immediate APIs retain
four-request capacity semantics. active() includes accepted waiting requests.

Tests exercise eight accepted requests completing via synthetic DNS packets and
actual rustls peer TLS sessions with only four transport slots, FIFO promotion,
full queue rejection, cancellation of waiting IDs, initial timeout/stalled poll
budgets, backwards time, shutdown once and rejected HTTP/TLS/DNS/port inputs
without consuming IDs even while transport capacity is occupied. No external
Google or native guest result is claimed by these host tests.
