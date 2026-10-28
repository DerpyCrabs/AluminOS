# Rejected next-free-block prefetch trial

Spark3 run.UTURnwf9; osmiprefetch01@282592eefd85e9eec1d133cff4669d480606069e8482600325f410d453a334cf.
CPU5 before startup, one vCPU, 8GiB. Pinned compiler and engine archives unchanged.
32 cells / 96 samples pass; checksum14311496671761433851. QEMU manually stopped
after the complete allocation matrix; no Google or Speedometer acceptance is
claimed for this diagnostic. Candidate remains off by default.

Comparison is against owned-blocks-native03, same OS mapping implementation.
Mode0 is the changed public mimalloc family; mode1 is the unchanged private frg
control. See medians.json for all cells, including regressions. Public 1MiB
random allocator-only32.80->34.62ns (+5.6%); 1MiB with payload92.47->101.58ns
(+9.9%). 512MiB random allocator-only239.70->226.98ns (-5.3%), but several
other cells regress and unchanged control variation is significant. This is
not a broad benefit; do not promote or spend a full browser run on this trial.

Object disassembly confirms the optional null check and PRFM PLDL1KEEP after
the existing free-list pop. No metadata, ownership, lifetime or payload semantics
changed. os-derivative.json retains exact preparation/build commands and hashes.
The fresh frozen recipe24 predates the descriptive mimalloc_prefetch report
boolean; its exact prepare command records --prefetch-next instead.
