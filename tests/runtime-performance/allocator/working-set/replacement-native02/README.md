# Controlled replacement working-set diagnostic

osmiworking01 in run.TcZNRv2K, Spark3 CPU5, one vCPU/8 GiB. The launch helper
pins QEMU before guest startup: recorded affinity approximately monotonic
560451898982314, entry560474524439312 and pump-after-diagnostic560495350873328.
All32cells/96samples and checksum14311496671761433851 pass. Raw medians are in
medians.json. Mode0 is public mimalloc, mode1 is the private accepted frg pool;
metadata uses the public allocator for both. This is the unchanged working-set
body, not a browser workload or a matched allocator-call boundary.

At512MiB random/outside, exported mimalloc median245.05ns/pair versus directfrg
152.17ns; at1MiB32.50 versus24.69ns. Several other cells also favor frg, despite
the replacement's better fullbrowser score27.94. Do not infer a universal win.
The separate late-affinity attempt is retained in replacement-uncontrolled01.
A clock-envelope calibration and Linux host backing differences remain relevant
when comparing these short timed regions across operating systems.
