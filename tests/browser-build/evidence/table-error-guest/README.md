# Actual mapping failure diagnostic

Spark2 `/tmp/aluminos-browser-table-error-guest-01`, invocation
`run-1793059975860327075-1328535`, guest
`x86_64-browser-1793059978020659425-1328535`.
ELF SHA-256: `c094a7ef2f0498442b7da043226d2b1f8420fb41594b61c46233392a19445a41`.

Actual HTML delivery succeeds (HTTP 200, 2002 bytes, finish=0), then owned map
preflight reports `Manifest(Capacity)` and terminates. The result remains failure.
No capture or browser acceptance is claimed. Full layered source provenance and
prior linked input remain under the runner's `diagnostic-linked-input` directory.
