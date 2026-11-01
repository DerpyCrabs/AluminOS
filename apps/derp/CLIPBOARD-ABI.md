# Compiled clipboard ABI checkpoint

Memory05's clipboard result remains blocked. Its served frontend does not use
the native snapshot/complete API, even though the kernel provides it. The exact
compiled paste context calls `hasFileClipboard()` then legacy `paste(directory)`;
the authenticated Bindings table maps legacy paste to `unavailable`.
The current adapter source7e63 uses read/complete and ordinary app file jobs.
Source tests alone cannot qualify an older served bundle.

| Input | Served entry SHA prefix | Compiled native read/complete calls | Static compatibility | Runtime |
| --- | --- | --- | --- | --- |
| Frozen Memory05 reserve | f4b209dbe495 (`index-Co2cXElS.js`) | 0 / 0; direct legacy paste | incompatible | copy blocked; move not reached |
| Fresh owned build01 | fad0a97cfc6c (`index-Dw_jPApg.js`) | 1 / 2; adapter has3 call sites | compatible | no guest run |

Both rows bind source helper
7e63e67c7489d0df2053fb60d039f329c151cdceb86b2c6895179ff830624498,
Bindings sourceb0c88c1f1c9748c1946b01873c29e6137ba08cf73e8c4385857ab834c14ade84,
kernel0affdd6ac55db5b2cc37a5f2ce4acf287a0eebd73d71d9b34ec21ba2d9661a6d
and its authenticated source manifest9bab15c3. The kernel links all three
clipboard method names; source registrations bind the expected typed functions
and arities. This is static evidence, not a runtime read/complete receipt.

`compiled_clipboard_abi.ts` authenticates the exact asset set, source/bridge
manifest and kernel bytes, then parses the reachable compiled module graph with
the pinned installed Rolldown parser. It checks calls on the actual helper's
bridge parameter, scoped POST/poll URLs and real references to that helper.
Strings/comments, unused adapters and unrelated generic job code cannot qualify.
Memory05 contains66 frontend files plus its separately declared ordinary-browser
HTML fixture; only that exact additional file is admitted.

Spark3 `compiled_clipboard_controls.py` passes13 cases: fresh and actual frozen
bundles, missing read/complete, wrong scoped URL, unused decoy, wrong hash,
missing/extra/linked asset, wrong kernel, wrong arity and unavailable read target.
Initial audit failures from template-literal handling and the separately pinned
ordinary document remain retained. No product bridge or frozen input changed.

The fresh copy was built with the existing `apps/derp/build.py` and pinned
Bun1.4.4 in `artifacts/derp/clipboard-abi01/fresh/source`. The driver already copies
and builds the adapter correctly. Postbuild audit proves the read-only reference
sources unchanged, no fresh symlink escapes and unchanged Bun. Fresh provenance
SHA9d4f0fca8d133906bcb9f52fc1f2d8a6d7c098d94b7a6d6ebd69c8547421400e.

All raw inputs, failed audits, build/tests and controls live under Spark3
`/home/crab/Projects/AluminOS-apps-20261031-c2806582/artifacts/derp/clipboard-abi01/`.
`compatibility-matrix01.json` SHA48d90972b2fe710a0a0cf5aba80eb5966b677fa23d8b49e1d7d2f7429308be00
binds raw serial/gateway/action/capture hashes and both bundle rows. The old final
capture was inspected: CopyTarget shows only keep.txt17bytes. Native set was
accepted for view13; no read/complete or POSTfile-jobs followed. CopyTarget's
read-only directory audit agrees. This demonstrates a compiled ABI gap without
isolating every possible input/timing cause of the blocked stage.

Reproduce with `python3 -B apps/derp/tests/compiled_clipboard_controls.py
artifacts/derp/clipboard-abi01 <fresh-ignored-output> --bun
artifacts/bun/bun-linux-aarch64/bun` on allocated Spark3. A separately reviewed
new image/candidate and actual clipboard guest workflow remain required.
