# Native public rpmalloc working-set check

run.7jN0wTk2, osrpmallocworkingset01@374d11e527156bcca10d6eb8c8029448c896fbbd19e511e7a95ec0e69d2eb2d8.
Spark3 CPU5 / ARM KVM / 1vCPU / 8GiB. All74 engine/dependency archives unchanged.
The existing diagnostic passes32cells,96samples with expected checksum
14311496671761433851. Mode0 is public rpmalloc; mode1 is the unchanged private
frg MemoryPool control. Retains all1/16/128/512MiB working sets, random/burst64,
payload-touch inside/outside, three samples each. Each timed sample visits1024
pairs; large cells are not equivalent to full steady-state host throughput.

Google HTTPS consent rendered correctly after the diagnostic; no repeated search
acceptance is claimed for this run. Manual stop before the120-second deadline.
This verifies general workload correctness and records costs, not a second
Speedometer result or universal allocator superiority. Raw samples, full serial,
medians, affinity, input artifact selection and manual-stop evidence retained.
