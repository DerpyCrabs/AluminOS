# Pinned Speedometer HTTPS scaffold

`server.py ROOT TLS_DIRECTORY LOG_DIRECTORY` serves the exact prepared official
Speedometer 3.1 tree at `https://aluminos.test/speedometer/`, bound only to
`127.0.0.1:8443`. Parent must supply the existing fixture's `server.pem` and
`server.key` in TLS_DIRECTORY and retain its invocation CA/guest root through the
existing authorization path. This script neither generates certificates nor
changes xtask process ownership.

Example on Spark3, with fresh dedicated logs:

```sh
python3 toolchains/speedometer/server.py \
  /home/crab/Projects/AluminOS-runs/speedometer-3.1-1386415/Speedometer-1386415be8fef2f6b6bbdbe1828872471c5d802a \
  INVOCATION_TLS_DIRECTORY INVOCATION_SPEEDOMETER_LOG_DIRECTORY
```

Before binding, the server authenticates the entire 1118-file tree against the
pinned full manifest SHA256
`6c85fe68284f7d0aa4e561b378fda244b7d47e5843bcfbfd2f707e40da6ebd22`, and verifies
prepared version/revision/count. Extra/missing/changed files and any symlink
reject startup. This manifest identifies the exact upstream preparation described
in README.md, rather than trusting a caller-selected replacement manifest.

Requests require exactly one `Host: aluminos.test` header (no port suffix).
`/speedometer/` is stripped to the authenticated root. Nested directory indexes
are served, URI queries do not affect filesystem resolution, and `.js`/`.mjs`
use `text/javascript`. No script, result hook, URL or upstream file is injected
or rewritten. GET and HEAD are supported; successful responses use actual file
bytes, Content-Length, explicit MIME and Connection: close.

Decoded paths are bounded to 4096 characters and reject dot components, malformed
escapes, NULs, backslashes and non-origin-form requests. Files are opened relative
to a retained root directory descriptor with O_NOFOLLOW on every component. Each
served file is rehashed against the authenticated manifest, limiting change after
startup. Files above 64MiB reject. The preparation root must remain controlled by
the parent; ordinary filesystem ownership is not a hostile-host boundary.

At most four accepted client sockets have TLS/HTTP worker threads. Excess clients
are closed; the listen backlog is also four. TLS handshakes occur inside the same
bounded workers, with 10-second socket inactivity and absolute connection-lifetime
timeouts, including partial/trickled requests. The absolute watchdog only shuts
down its socket; it does not process requests or invoke upstream code. Responses
and connection errors go to JSON-lines evidence, with actual target/Host,
authenticated relative path, status, byte length and SHA256 for served content.
`requests.jsonl` is created exclusively to prevent overwriting prior evidence;
use a fresh dedicated log directory. `ready.json` records actual PID, bind,
revision/manifest, root and bounds. Parent owns process lifetime and teardown.

## Spark3 verification

Retained run: `spark-3:/home/crab/Projects/AluminOS-runs/speedometer-server/`.
`tests/test_server.py` is restricted to Spark3 and uses the real prepared root,
not a miniature replacement tree. Run with SPEEDOMETER_ROOT, HTTPS_FIXTURE and
SPEEDOMETER_EVIDENCE naming that root, the unchanged xtask/https_fixture.py and a
fresh evidence directory. It generates ephemeral fixture TLS keys only for its
server process, uses the generated CA with hostname validation, and does not
retain private keys.

All three tests pass in 10.348 seconds:

- Exact tree authentication, all 32 suite entry documents, nested index handling,
  and JavaScript MIME for every actual `.js`/`.mjs` asset.
- Traversal, invalid prefix/escapes and symlink rejection.
- Actual verified TLS GETs of the root with query, main.mjs and a nested directory
  index; exact byte/MIME/hash checks; wrong Host, traversal and missing-file
  responses; four concurrent clients and rejection of a fifth; a trickled request
  terminated by the absolute lifetime bound despite ongoing input.

Final logs, actual request records and source hashes are retained under
`evidence/server/`. No local tests/builds, browser interaction, completed
Speedometer workload or benchmark score is claimed. Parent integrates the
harness/guest lifecycle and eventual runtime acceptance separately.
