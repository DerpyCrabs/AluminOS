# Browser build and resource ownership checks

On a Spark runner with Rust in PATH:

```sh
python3 tests/browser-build/test_build.py
```

The test compiles the actual build script and resource-token module on the host.
Synthetic archive files exercise only emitted link arguments and input selection.
Genuine archive/hash provisioning is separately verified by `tests/browser-inputs`.
The resource token keeps the image-owned copy, not the tested module's slice.

Saved red/green evidence is in `evidence/`; see ADR0076 for scope and costs.
No full kernel linking or guest acceptance is implied.
