# Chunked HTTP through actual TLS fixture

The direct-client rejection case formerly treated a valid complete zero-chunk
response as unsupported. It now rejects unknown `Transfer-Encoding: gzip`.
New `real_tls_chunked_response_emits_decoded_body_and_one_finish` verifies empty
chunked and 20KB multi-chunk responses through the existing in-memory TCP and
actual rustls TLS fixture: status headers, exact decoded body, unchanged request
Host and exactly one same-ID successful Finish. Chunk extensions and the codec's
supported X-Checksum trailer are included. This is synthetic host transport/TLS
fixture evidence, not external HTTPS or guest acceptance.

Spark1 retained run `/home/crab/Projects/AluminOS-http-chunk-client/`:
`cargo test --locked --offline --test client -j8`, final exit 0, all 12 client
integration tests pass (existing direct-route/DNS cases included). Exact tested
source/lock hashes are retained. No implementation, local lock, kernel or harness
change was made; no local builds/tests.

`first-obsolete-rejection.log` retains the old test's failure against the working
chunked decoder. `first-disallowed-trailer.log` retains the first new test attempt:
it used X-Checked, correctly rejected by the bounded trailer allowlist. The test
was corrected to the existing supported X-Checksum example; the implementation
was not changed to accept an unrelated trailer. These failures remain separate
from `client-final.log` / `client-final.status`.
