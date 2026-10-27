# Real browser provisioning checks

Run on Spark2, from a checkout with the recorded source evidence:

```sh
python3 tests/browser-inputs/test_inputs.py toolchains/cxx/browser-inputs.py
python3 toolchains/cxx/browser-inputs.py /new/empty/browser-inputs
```

Defaults locate the previously built real archives under
`/home/crab/Projects/AluminOS-cxx-entry` and the genuine allocator bridge. Optional
`--entry-root` and `--bridge-object` relocate inputs but retain exact hashes.
No compilation occurs. The archive group excludes the final bridge object;
`resources.tar` is separately listed in the immutable input manifest.

Retained Spark2 result: two tests pass, checking order, byte/hash identity,
read-only outputs, provenance, output reuse, changed/missing inputs, collisions
and path escape. `red.log` records the absent implementation before writing it.
`provision.log` is empty on the successful actual invocation; its complete
manifest and provenance identify the frozen 406 MiB input set. The original
output remains `/tmp/aluminos-browser-inputs/frozen` on Spark2.
