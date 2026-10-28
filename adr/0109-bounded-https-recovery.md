# ADR0109: bounded fresh-connection HTTPS recovery

Status: implemented; focused TCP/TLS tests pass on Spark2. ARM guest recovery
verified after a deliberate real TLS socket closure, rendered page and physical
QMP Start interaction; diagnostic timeout/no benchmark score retained explicitly.

Diagnostic run.mWxzy1sT lost a Flight script after TLS Closed and stalled at426/480.
The old HTTP owner emitted Finish immediately on every transport closure. This
change addresses recovery, not the underlying cause or synchronous score gap.

A Session may make one fresh connection attempt after transport/unclean TLS EOF,
or clean EOF with an incomplete response, only before any authenticated response
byte has arrived. Before application bytes enter TLS, every method is eligible;
after that only GET/HEAD are eligible. Partial headers/body, authentication or
record errors, HTTP parse errors, cancellation, capacity and timeouts cannot retry.
The automatic retry cannot itself retry. This follows the conservative retry
conditions of RFC9110§9.2.2 and RFC9112§9.3.1:
https://www.rfc-editor.org/rfc/rfc9110.html#section-9.2.2
https://www.rfc-editor.org/rfc/rfc9112.html#section-9.3.1

The original request ID, bytes, deadline, remaining poll budget, response bounds,
accepted authority and fixed/resolved endpoint remain owned. The failed connection
is released before allocating its replacement. Transport is Unbound across any
fallible replacement operation, preserving exact release/cancel ownership. No
second admission, extra live slot or duplicate terminal callback is introduced.
A Retrying event records the original error; the OS bridge logs it without calling
the browser. Exactly one final Finish still removes the native/C++ ID mapping.

TLS fresh_connection constructs a new Rustls connection from immutable retained
configuration and server name. No record/plaintext state is reused. Roots, entropy
provider, live clock and ALPN remain unchanged; resumption/early data stay disabled,
and certificate/name/time validation occurs again. No increase to any timeout.

Evidence: tests/runtime-performance/http-retry/. Actual TLS tests cover GET and
unsent POST recovery, refusal to replay a sent POST, partial header/body, a second
closure, wrong root on the replacement, original deadline and remaining poll budget,
and cancellation after retry. Existing22-client-test suite passes. Native diagnostic
fixture closes a real authenticated socket once before the root page response;
all served resource bytes remain manifest-authenticated official files. That run
is not a benchmark score or public-network performance acceptance.
