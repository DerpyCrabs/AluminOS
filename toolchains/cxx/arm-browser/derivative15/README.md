# Prepare-only closure investigation

No copy, preparation, configuration or build has been run. No active lock or
historical input was changed. This directory is not an accepted derivative.

`inventory.json` retains the complete ordered accepted 76-archive manifest,
allocator-bridge identity, authenticated download lock entries, accepted overlay
lineage and outstanding configuration/provenance blockers. It intentionally does
not equate a browser compilation database with the complete foreign closure.

`recipe/prepare-sources.py /ABSENT/ISOLATED/OUTPUT` is an executable **source-only**
candidate for Spark2. It verifies `recipe-inputs.json`, snapshots recipe material,
downloads SHA256-authenticated clean archives, runs existing preparation-only
patch recipes and stages accepted overlays. It never reads dirty dependency
source trees, compiles, configures, links, modifies old inputs or updates locks.
Output is explicitly marked `full_closure_ready: false`; errors preserve the
partial new directory for inspection and a rerun refuses that directory.

This is not yet the requested complete reproducible source/config preparation.
Do not use its output to build until the blockers are resolved. In particular,
generated target headers and all76 archive build/config recipes are not yet
authenticated; no full-closure command plan has been produced. Source-only
preparation does not establish that all accepted header precedence is retained.

Read-only remote inspection found Spark2's native-source contains avif, brotli,
dav1d, expat, fastfloat, ffmpeg, fontconfig, freetype, gn, gperf, harfbuzz, highway,
icu, jpeg, jxl, ladybird, libtommath, libxml2, llvm, mlibc, openssl, png, sdl,
simdjson, simdutf, skia, sqlite, webp, woff2, zlib. LLVM contains separately pinned
cmake/runtimes/libcxx/libcxxabi/compiler-rt trees. mlibc additionally needs frigg
and freestanding C/C++ headers; JPEG XL needs skcms. Downloads are present but
were not rehashed during this inspection. Spark1 retained build configurations
and accepted refresh14 inputs; its source inventory is insufficient for a clean
full dependency rebuild.

There is no refresh05. `diagnostic.py` creates `diagnostic-05`, and `wake.py`
derives refresh06's manifest directly from refresh04. The stack-check diagnostic
must therefore not be imported into accepted input14 lineage.
