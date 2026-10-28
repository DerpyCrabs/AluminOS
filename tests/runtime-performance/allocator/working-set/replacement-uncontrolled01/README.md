# Working-set correctness only: late affinity

osmiworking01, run.3zHzRUhE passes all32cells/96samples and checksum
14311496671761433851. CPU5 pinning landed near the end of the diagnostic, so
these timings are NOT an accepted controlled comparison. A separate corrected
launch pins the QEMU before startup. This run remains distinct.

Guest entry ns560276621097104; pump aftersmoke ns560297465873424.
The affinity record's host mtime1793146915021584797 converted to approximate
host monotonic ns560296218413368, near the end. Conversion is an observation,
not a substitute for pinning before startup.
