# Bounded chunked response codec

Spark3 retained run: `/home/crab/Projects/AluminOS-runs/origin-parser-tests`.
Command: `cargo test --manifest-path services/http/Cargo.toml --test http -j8`.
Result: all seven codec tests pass. Tested source hashes are retained alongside
logs. The full suite was also run: its existing client rejection test expects a
valid zero-chunk response to fail; that stale assertion is assigned to the client
owner. See chunked-all-tests.log (10 other client tests passed).

Framing follows RFC 9112 section 7.1:
https://www.rfc-editor.org/rfc/rfc9112.html#section-7.1

The decoder accepts only a single chunked transfer coding; CL+TE, repeated TE,
unknown codings and close-delimited bodies fail. Limits: 4096-byte individual
header/chunk/trailer lines; 16384-byte header and trailer sections independently;
128 fields in each section; BODY_LIMIT or a lower caller bound for decoded bytes.
Chunk extensions are validated then ignored. Trailers are validated, discarded,
and never merged into original response headers. The conservative supported
trailer names are Server-Timing, X-Checksum and X-Trace; other names fail,
including framing, authentication, representation and security fields.

Completion requires the terminating empty trailer line. Every input byte split,
single-byte feeding, every truncated prefix, ambiguous framing, overflow,
delimiter/extension/trailer errors and resource boundaries are exercised.
HEAD and 304 metadata are bodyless; 204 rejects framing fields.

The retained google-host-headers.txt is a HOST curl diagnosis supplied by the
parent task, showing actual Transfer-Encoding: chunked. It is not native guest
Google acceptance and no guest rendering/search/Speedometer result is claimed.
