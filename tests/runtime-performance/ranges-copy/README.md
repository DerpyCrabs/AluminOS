# General short-range copy experiment

Diagnostic only; not linked into the kernel. The candidate derives from the
accepted scalar copy/move routine, classifies all lengths0..32 before larger
ranges, and uses two bounded8-byte chunks for lengths8..16. It does not dispatch
on a benchmark or on exactly16. All loads precede stores for short overlaps;
the original long forward/backward paths remain.

Spark1 run AluminOS-ranges-copy01 uses pinned Clang19.1.1, CPU5 and the existing
full copy matrix. All exhaustive small alignment/overlap and exact guard-page
checks pass. All29376 timing rows are retained (408cells ×3implementations ×24
samples including3warmups). Several short lengths improve about9–14%, but
length16 is effectively unchanged. Some unaligned33-byte cases regress about
12%, and aligned1KiB memcpy regresses about6%. No native activation or benchmark
run follows: this is not yet a broad enough improvement to replace production.
No general-performance claim follows from one host matrix.

The copied harness and run.py retain commands, environment, source/binary
hashes, raw timings and disassembly. The source is
arch/aarch64/memory-routines/ranges-copy-candidate.s; default remains candidate.s.
