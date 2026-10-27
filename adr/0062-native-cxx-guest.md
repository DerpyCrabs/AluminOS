# ADR 0062: Native C++ guest acceptance

Status: implemented harness; actual guest acceptance requires retained runner evidence.

The x86-only `cxx` image extends the Network case. It performs the actual native
HTTPS request before invoking the C++ smoke and then reaches the ordinary display
and PASS boundaries. It shares Network's launch-v3 modules, exact CPU, pinned
network firmware and emulator, HTTPS nonce and server transcript checks, bounded
clock and QMP continuity checks, and actual scanout acceptance.

Run `scripts/remote.sh test --target x86_64 --case cxx`. Explicit Cxx selection
requires x86_64 before any remote transport or build. Default tests append Cxx as
the fifteenth case and skip it on ARM. The configured Spark runner retains each
invocation; builds remain limited to eight jobs by the remote wrapper.

Before the kernel build, `toolchains/cxx/native-inputs.py OUTPUT` freezes twelve
archives from the group in `personality/libc/native-entry/evidence/sections-x86_64/04/after.command.json`.
Nine hashes come from `native-entry/evidence/x86_64/hashes.json`; the three section
replacements (`libc.a`, `liblagom-ak.a`, `libicuuc.a`) use `04/artifacts.sha256`.
The actual allocator bridge is copied from
`/home/crab/Projects/AluminOS-libc-runtime-0058/evidence/allocator-bridge.o` and checked
against `personality/libc/runtime/evidence/bridge-object.sha256`.

Default archive paths retain the recorded Spark2 `/home/crab/Projects/AluminOS-cxx-entry`
root. Explicit `--entry-root` and `--bridge-object` options relocate files without
changing their pins. Output must be new or empty; copied contents are verified
again, files become read-only, and the output directory becomes read-only.
`link-inputs.txt` contains archive basenames in group order followed by the bridge
object. `inputs-manifest.json` records original and actual sources, sizes and
hashes; `provenance.json` records hashes of the evidence defining these inputs.
There is no archive rebuild, merged closure, or stub import path.

The harness provisions once into the invocation's `cxx-inputs` directory and sets
`ALUMINOS_CXX_INPUTS` on the actual cargo builder. The kernel build owns the final
link, archive roots and linker script; lifecycle, IFUNC and TLS startup remain
owned by the kernel and architecture implementation. Genuine archive roots are
`aluminos_native_entry_v1`, `aluminos_libc_tcb_layout_v1`,
`aluminos_libc_construct_tcb_v1`, `aluminos_libc_publish_initial_tls_v1`, and
`_ZN5mlibc9init_libcEv`; actual bridge references come from the runtime owner.
The actual linked kernel is retained with the invocation, not substituted with
a layout fixture from `tests/cxx-layout/evidence/native-final`.

`scripts/test-cxx.py` requires one exact, completed line:

```
AluminOS: CXX entry=0 constructors=<positive> tls=<positive> thread=<positive> returned=true
```

Each numeric evidence field is canonical positive decimal bounded by `u64::MAX`.
The line must follow the single HTTPS completion and precede the single DISPLAY
ready and TEST PASS records. Duplicates, truncation, zero/overflow, malformed
fields, failure diagnostics and reordered completion are rejected. This parser
adds a gate; existing HTTPS nonce/server and display/process checks still decide
acceptance. `--fixtures` provides positive and negative host-only parser checks.
