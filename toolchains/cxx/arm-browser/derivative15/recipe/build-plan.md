# Isolated full closure candidate

`build-closure.sh /NEW/PREPARED/ROOT` consumes the output layout of
`prepare-sources.py`; it does not prepare dirty historical sources, activate a
lock, deploy, or accept a derivative. Run only on Spark2, with no competing
compiler workload that would exceed the aggregate limit. `CXX_JOBS` defaults to
4 and must be 1–4. Baseline uses the strict policy in the snapshotted recipes;
`ALUMINOS_NORMAL_RAM` defaults to 0 and accepts only 0/1. The driver pins this
policy, worker count, preparation manifest and all snapshot file hashes on first
invocation; resume rejects changes. Normal-RAM policy is supplied by the canonical recipe implementation, not by
rewriting recorded compile commands here.

The source manifest is verified before intentional source overlay installation.
Accepted custom sysdeps replace the mlibc port before headers/configuration.
Allocator13 replaces the canonical allocator source, internal allocator header
and frigg slab header, so transitive consumers see the accepted definitions.
Accepted runtime ABI headers are installed into source sysdeps and restored to
the sysroot immediately after the headers stage (which otherwise copies the
older personality headers last). Heap13, adapter14, FontPlugin09 and entry10
must already have been staged by source preparation.

Build order is bootstrap → headers → accepted headers → libc → builtins →
localized libc++/libc++abi → simdutf/fastfloat → host ICU/deps/Lagom generators/
gperf/GN → target ICU → simdjson/libtommath → OpenSSL → zlib/libxml2/SQLite →
font dependencies → image dependencies → SDL → font-enabled Skia → FFmpeg →
LibWeb/LibWebView → entry and allocator bridge → ordered 76-archive collection.
FFmpeg configures after libc because it inventories the actual exported symbols.
The separate JS/gfx/media investigation stages are unnecessary for the final
native-browser target graph.

Before using this candidate, the integrated snapshotted recipes must provide
accepted fine-section policy and `ALUMINOS_NATIVE_SURFACES=1` for surface
consumers. The driver does not infer these definitions from old archives.
Generated headers come from clean stage configuration, not copied historical
build directories. Provenance and semantic equivalence of those configurations
remain review obligations.

Each stage retains an immutable attempt directory with command, output and exit
status. Failure stops the driver. After diagnosing and correcting the failed
stage, use `--resume`; passing stages are skipped. A failed build tool may need
its newly created build directory corrected or removed before retry; the driver
does not erase evidence or guess a recovery. Do not reuse successful stage stamps
after changing their inputs or policy: create a new prepared root for that case.

Entry inherits the configured Engine.cpp command; allocator bridge inherits the
configured mlibc allocator.cpp command and explicitly prepends accepted headers.
Missing or ambiguous compile commands fail. Collection resolves exactly the
inventory's ordered archive names from the new target build/sysroot, fails on
missing archives or ambiguous builtins, and records fresh hashes. It does not
compare against old archive byte hashes, which naturally change after a clean
policy rebuild.

The resulting manifest says `accepted: false`. Remaining gates are authenticated
member-to-source coverage for all 76 archives, generated-resource/assembly
policy, closure-link evidence and runtime acceptance. Compiler builtins include
assembly: canonical flag changes must distinguish C/C++ from assembly. This
script is an orchestration candidate, not a declaration that those gates passed.
