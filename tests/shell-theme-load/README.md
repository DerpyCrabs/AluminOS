# Allocation-free theme failure report

Only `initialize_client`'s existing theme-error branch changes: it reports and
still returns5 with output null, without advancing `last_view` or allocating a
VM/view. No fallback, cache or theme/graphics algorithm changes. Successful and
page-exception initialization retain their original order and lifecycle.

`ThemeLoadDiagnostic.h` uses the byte-identical existing `retention-log.h` and
its native LibcLog route:1024-byte stack buffer, integer fields, no formatter or
allocator. Error kind and errno classification remain distinct. Signed error
codes use magnitude plus a negative flag (including INT_MIN); borrowed literal
bytes are identified by exact length and FNV-1a64, including embedded NUL bytes.
The relative header include reuses the existing logger without a new compiler
search path or duplicate logger implementation.

On mind only:

```sh
python3 -B tests/shell-theme-load/test_initialize_client.py
```

Four controls compile and execute the actual extracted production function with
controlled surrounding graphics/VM primitives. Fixed errno/syscall/literal/
negative-code cases prove status/output/last-view ordering and no diagnostic
allocation; success, page exception and invalid identity/dimensions remain
unchanged. The pinned original function fails the required diagnostic assertion,
and an injected malloc fails the allocation trap. Actual logger/runtime headers
are used. The controlled Error API matches the authenticated SDK Error.h; a full
SDK Embedding object compile validates the real API separately before any guest.

Mind raw outputs: `artifacts/platform/theme-load-controls02.log` and unique
`artifacts/platform/theme-load/production-*` directories with compiler, input
hashes, exact argv, build and all positive/negative execution logs. Tests run on
mind, never on the coordinator or Sparks. This checkpoint makes no guest or
underlying theme-error root-cause claim. Spark2 cross-compilation is build-only
from the owned platform cross tree using the existing image03 Embedding command.
