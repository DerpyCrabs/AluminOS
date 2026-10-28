# Runtime performance sources and evidence

Commit test/probe source, build recipes, patches, artifact-selection descriptors,
hash pins, compact acceptance/results and configuration. Keep the final accepted
memory-interface screenshots and original Speedometer timing JSON. Failed and
successful attempts remain separately identified.

Generated bulk is ignored in place: raw serial/QMP/HTTPS logs, framebuffer dumps,
intermediate screenshots, profiler samples and expanded reports, disassembly,
compiler dependency/object files, full source inventories, downloaded archives,
and full experimental copy matrices. Nothing was deleted during cleanup. Existing
SHA256SUMS and report references still describe the retained run, including ignored
files; they are not a manifest of files distributed by Git. Do not rewrite old
attestations to pretend the reduced source checkout contains full evidence.

The per-experiment READMEs identify Spark run/build roots; local originals and
ignored target/remote-evidence retain raw data. A fresh Git checkout contains the
recipes and compact evidence, not those local archives. Reproduce builds/tests on
Sparks with the pinned tools and at most eight jobs. Do not force-add generated
outputs after a run. Required firmware artifacts and prior tracked x86 evidence
are outside this cleanup.

Latest accepted milestone: memory-interface/native01/ (Speedometer2.0),
memory-interface/google02/ (real Google search); google01/ is a separate timeout.
