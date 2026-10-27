# QEMU 8.2.2 deadline + invariant TSC + real libslirp

The network-only derivative of ADR0015 is frozen on **Spark2** at:

- Root: `/home/crab/qemu-tsc-deadline-slirp`
- Executable: `build/qemu-system-x86_64`
- SHA-256: `a958341cffa899c9303db4891598f8e84c823544e6131e2a4cb46a8178517072`
- Firmware directory: `src/qemu-8.2.2/pc-bios`
- Parent-format ROM manifest SHA-256: `ec54e007def69f4a8bc4dbbb48944b1dfd766e880fa75b8f7e077d26be389db4` (unchanged).

See [ADR0056](../../../adr/0056-qemu-user-network.md) and
[evidence/provenance.txt](evidence/provenance.txt). No parent pins or launch
contracts are owned here.

## Recipe

Copy this directory to Spark2 and run `bash build.sh` there. The script refuses
other hosts and an existing output root. Set `QEMU_SLIRP_ROOT` to a **fresh**
absolute path for another build. It consumes the preserved ADR0015 installation
at `/home/crab/qemu-tsc-deadline-invtsc` as its verified archive/patch/tool cache
and exact resolved dtc source. It downloads the exact libslirp Ubuntu packages,
checks every input hash, extracts dependencies privately (no sudo/system
installation), reconstructs QEMU from its release archive and ordered patches,
and verifies source equality before and after building. Keep the old installation
and retained packages available; this is a reproducible recipe, not a claim of
bit-identical output across paths, compilers or host updates.

Directories are separate: `src/`, `build/`, `output/`, `downloads/`, `sysroot/`,
`venv/`, `proof/`. Only the x86_64-softmmu executable is built, with `ninja -j8`.
The copied static libslirp archive is selected through the private `slirp.pc`;
no shared libslirp is needed when the executable is copied into a run directory.
Other host libraries remain dynamic, with versions recorded in provenance.
The ELF retains the absolute RUNPATH
`/home/crab/qemu-tsc-deadline-slirp/sysroot/usr/lib/aarch64-linux-gnu`, including
when copied into a run directory. Retained `ldd` evidence resolves those other
libraries from system paths; qualification relies on the trusted Spark2
host-library environment, not a hermetic executable or arbitrary-host portability.

The build script includes the bounded paused startup/QMP smoke. It supplies no
guest image and never resumes the virtual machine. It does not run Linux,
AluminOS, OVMF acceptance, or a broad test suite.

`verify-artifacts.sh` creates the parent-format ROM snapshot in `output/pc-bios`
and compares its hash with the existing pin. It uses `rom-snapshot.py`, an exact
copy of the parent's existing snapshot implementation at implementation time.
`output/qemu-system-x86_64` is an additional read-only copy of the frozen binary;
parent uses the requested `build/qemu-system-x86_64` layout.

## Retained evidence

`evidence/` includes configure/build logs, old/new configuration and provenance,
static link proof, complete ROM manifest, paused QMP transcript and compressed
full source/failure-run inventories in `source-inventories.tar.gz`. Extract that
archive before comparing with the JSON hashes in `artifact-verification.txt`. `__pycache__` is the sole source
comparison exclusion; raw inventories retain even those files. All 74,996 other
source files (including dtc metadata) match exactly before and after the build.

The first preparation stopped safely because archive extraction lacked the old
build's fetched dtc subproject. `build-driver.log` preserves that stop;
`resume-build.sh` and `resume-driver.log` record the continuation after copying
the exact dtc tree. The final `build.sh` incorporates that preparation step.
No QEMU source edits were made to fix this preparation issue.
