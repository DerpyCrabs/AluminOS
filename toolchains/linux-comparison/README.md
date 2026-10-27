# ARM Linux Ladybird performance comparison

Completed genuine Speedometer2.0: **Linux30.49**, **AluminOS7.046** runs/minute
(**4.327×** score ratio). Both use the pinned engine,Clang19.1.1,O3,CPU painting,
1vCPU and960×668/DPR1. Linux uses8GiB at the user's direction; the retained
AluminOS run used2GiB. Platform libraries/frontends and diagnostics differ. The effective Linux
CPU target is `-march=native`, unlike native AluminOS ARMv8-A; the score gap
therefore includes code-generation differences.
Both runs emit the same Inferno errors, so these are diagnostic results rather
than clean compatibility passes or an isolated measurement of kernel overhead.

- [Comparison and per-suite/iteration data](evidence/comparison/README.md)
- [Linux completed result, screenshot and configuration](evidence/completed-03-8g/README.md)
- [Build provenance](evidence/build/README.md)
- [VM setup and access](vm/README.md)
- [Runtime recipes and known differences](runtime/README.md)

The Linux VM remains running on Spark3 with the result visible. SSH access:
`ssh spark-3 /home/crab/Projects/AluminOS-linux-comparison/recipe/ssh.sh <command>`.
The private key remains remotely stored. No host browser, mock networking,
changed benchmark workload, fabricated score or commit was used.
