# Initial x86 personality TLS verification

Standalone host crate importing production pure layout code. Production storage
is checked separately against real Frames/Pages in an isolated Spark source tree.
See [ADR 0059](../../adr/0059-x86-personality-tls.md) for the frozen parent API,
contracts, evidence limits and exact unsafe count.

Run only on Spark2/3, never locally:

```
python3 tests/personality-tls/verify-spark.py
```

The script requires the isolated `AluminOS-runs/personality-tls-0059/source` tree,
uses at most eight cargo jobs, records four behavioral negative controls followed
by the green suite, and temporarily hooks the real owner into the x86 kernel for
`cargo check`. It restores every mutation in `finally`. No linking or execution
of the owner occurs. `inspect-abi.py` additionally reads the existing Spark2
compiled C++ descriptor without rebuilding it. Evidence contains the original
missing-module red, behavioral reds, green tests, x86 check, fixture and ABI hash.
