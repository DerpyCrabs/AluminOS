X86 actual HTTP callback diagnostic, Spark2, 2026-10-27.
Runner /tmp/aluminos-browser-response-guest-01; invocation
run-1793058389271891719-1040775; guest
x86_64-browser-1793058391408832333-1040775.
ELF cf77cde4d11cad66c5ce4c839b92630fdc8eb691cee7960aefa0a8bd237986cf.
Exact source delta, archive manifest, ELF and build/layout logs retained in
runner diagnostic-linked-input; prior runs unchanged.

Actual C++ delivery observed: request 1 headers=200 fields=5, bytes=2002,
finish=0. The separate request 2 receives 400, bytes=343, finish=0.
Host confirms /browser nonce b5cc89a4f38f6948f83850f6d6c39761. This rules out
TLS failure or timeout for the main document. Browser acceptance still fails;
no HTML/IME success claim. Existing deadlines and callbacks are unchanged.

Upstream WebContent/PageClient.cpp starts a repeating paint-refresh timer to
queue rendering opportunities. NativeView only queued one at resize, explaining
its single blank surface before navigation completes. The next derivative adds
the same 16ms timer with stop/release on close, rebuilding NativeView AND Engine
because the owner field changes class layout. No fake paint or DOM content.
