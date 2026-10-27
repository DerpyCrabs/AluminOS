# 0069: Owned native HTTP messages

Status: message codec implemented; persistent TCP/TLS/browser binding pending.

The accepted HTTPS guest verifies one fixed nonce body. Ladybird requires the
actual response status, fields and HTML/resource bytes. Add `services/http` as
a separate pure message codec, preserving the accepted smoke without changing
its evidence. Native request ownership will drive the existing TCP/TLS services
and transfer owned codec events to the engine thread through direct calls.

Use a finite Content-Length/identity path first, matching the real host fixture.
Unsupported framing/encoding returns a real error; nothing fabricates decoded
bytes or successful completion. No HTTP cache, process/socket service protocol
or kernel POSIX surface is introduced. Request cancellation and exactly-once
terminal delivery remain duties of the future request owner, not this parser.

Normative basis: [RFC 9112 sections 3–6](https://www.rfc-editor.org/rfc/rfc9112.html#section-6.3).
Status/field syntax, origin-form request targets, message-length framing and
incomplete-message handling inform the codec. It deliberately rejects the
broader standard's unsupported transfer and close-delimited forms. The README
lists the exact supported subset and bounds; this is not general HTTP conformance.

Tests on isolated Spark3 exercise every two-chunk split of a real HTML response,
exact status/headers/body ownership, HEAD/no-body cases, framing ambiguity,
truncated/oversized bodies, field injection and unsupported compressed content.
Missing API and two behavioral encoding regressions failed before implementation.
All four tests pass and the x86 freestanding release library builds. Production
and test code add no unsafe or architecture-specific code. No guest or TLS
integration claim follows from these codec tests.
