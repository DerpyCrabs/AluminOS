# Expanded-alignment correction

The first public rpmalloc candidate (`osrpmalloc01`, native `run.b7u9Lr0O`)
stalled during allocation API checks and did not render the browser. It was
stopped before its existing deadline; this is a failed run, not acceptance.
The stage-instrumented `osrpmalloc02` was built but not run after the source
cause was identified.

The interface extends the pinned allocator alignment limit from 256 KiB to one
256 MiB span (exclusive); larger alignments use an owned prefix wrapper.
Upstream huge allocations still used a 16 MiB page mask to recover metadata.
The extension therefore required the huge-allocation metadata mask to use the
span size as well. Ordinary page geometry is unchanged.

On Spark2, the pinned Clang 19 compiler reproduced SIGSEGV at alignment 16 MiB
with the original extension. The corrected derivative passes zero- and 513-byte
allocations, usable-size, contents and free at powers of two from 128 KiB through
128 MiB. `results.json` retains both source hashes and exact commands. These
Linux-host checks establish the focused correction, not native browser acceptance
or a performance gain. Corrected native public-API and Google/search evidence is in ../public-native03.
