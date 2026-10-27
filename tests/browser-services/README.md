# Native browser service binding checks

Run only in an isolated Spark2/3 copy, at most eight Cargo jobs:

```sh
python3 tests/browser-services/verify-spark.py
```

The retained run used Spark2 (`spark-a862`),
`/home/crab/AluminOS-runs/browser-services-20261027`, nightly-2026-10-26.
No local build/test, ARM kernel build, VM, screenshot, or nested agent was used.
Pure Rust unit tests run on the Spark host; native production code and the C ABI
fixture compile for **x86_64-unknown-none**.

`evidence/red-missing.log` is the initial pre-implementation missing-crate failure.
Five semantic mutation runs each reach failing test assertions, then restore the
source. `green.log` contains eight passing tests of ABI size/offsets, finite URI
identity and fragment stripping, bounded request copy, owned premultiplied pixel
conversion, independent ID mapping, actual queue ordering/quit disposal of owned
completions, foreign release on success/rejection, and finite NIC-poll deadlines.
These are pure ownership/policy tests, not fabricated native network evidence.

`compile-spark.py` temporarily installs a dedicated compile feature and the two
actual new modules in the **remote isolated** kernel. It enables actual Host
presentation and actual scheduler/network/TLS dependencies, without combining
incompatible smoke-image features. It also excludes the three isolated dependency
workspaces. It restores main and manifests in `finally`. It emits the production
x86 object and checks the three service symbols and a constructor wrapper taking
actual Host/Scheduler/ThreadId/Inputs types. The module itself emits the exports;
there are no stand-in Host, NativeNet or scheduler implementations. The wrapper
is never called. `x86-compile.log`, `x86-symbols.log` and `fixture.rs.txt` retain the
result and exact wrapper. `x86-c-abi.log` records the successful freestanding C
compile against the unchanged exact browser-v1.h (successful clang is silent).

`source.sha256` matches the local binding sources. `provenance.txt` records the
runner/compiler and the snapshot hashes of the tested dependencies, ABI, adapter,
tests and scripts. `Cargo.lock` pins the standalone test resolution. The main
kernel Cargo.lock is only changed in the disposable remote copy.

See [ADR0074](../../adr/0074-native-browser-services.md) for the exact constructor,
once-only activation, authenticity, dispatcher and shutdown hooks. Native guest
scheduler wake/NIC reception/rendering and full browser acceptance remain pending;
these checks do not claim them. No existing parent activation path was edited.
