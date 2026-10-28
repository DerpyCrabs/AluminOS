# Bitmap-slab allocator screening

This is a private Spark1 host comparison, not native OS acceptance. It does not
interpose the host's public malloc/free, alter Ladybird, or claim a browser gain.
The sampled native rpmalloc fast path spends most attributed periods immediately
after a dependent free-list load (sampling skid prevents precise stall claims).
Jemalloc supplies an alternative metadata arrangement: bitmap slabs and
contiguous pointer stacks in its thread caches, rather than a free-list link in
each payload. Sources consulted:

- https://jemalloc.net/jemalloc.3.html
- https://github.com/jemalloc/jemalloc/blob/5.3.0/include/jemalloc/internal/cache_bin.h
- https://github.com/jemalloc/jemalloc/releases/tag/5.3.0

Pin: jemalloc5.3.0, VERSION5.3.0-0-g54eaed1d8b56b1aa528be3bdd1877e59c56fa90c.
Official release tar.bz2 SHA256:
2db82d1e7119df3e71b7640219b6dfe84789bc0537983c3b7ac4f7189aecfeaa.
Pinned Clang19.1.1, O2, ARMv8-A, no outlined atomics, four build jobs; same
settings as the existing rpmalloc host control. Jemalloc is static with a private
aluminos_je_ prefix, no stats/profiler/C++ interposition. Other allocator defaults
remain unchanged. nm confirms its public malloc/free symbols are not defined.
Exact configure/build commands, config.log, object/binary hashes, symbols and
disassembly are retained. environment-during-small01.txt is an actual later
snapshot during small-object work, not a fabricated pre-run snapshot.

The existing alternatives02 harness is reused with one private API variant.
Each allocator runs in a fresh process pinned to CPU5. Order alternates per cell;
all32 processes/96 samples pass content, unique-live-pointer and foreign-thread
free checks. Sizes64..32768, four working sets1/16/128/512MiB, random replacement
or64-object bursts, allocation-only or every-payload-cache-line touching. These
are general controls, not recorded browser traces. Larger allocation-only cells
favor jemalloc, but payload-touch cells often regress by up to about9.5%.

small01 changes only the size set to16/32/48/64/96/128/192/256/512/1024, matching
the range of the observed native fast-path symbol, not a benchmark-specific
sequence. It reuses the hash-verified allocator objects, with fresh harness
executables. All32 processes/96 samples pass. Jemalloc wins all16 median cells:
allocation-only rpmalloc/jemalloc ratios1.36..2.90; payload-touch1.14..1.98.
Raw samples and per-cell medians remain separate from the larger-object matrix.
These results justify investigating a native port; they do not establish that
its initialization, owned extent hooks, errno/alignment, TLS, cross-thread
reclamation or full browser behavior are accepted. Default allocator unchanged.
