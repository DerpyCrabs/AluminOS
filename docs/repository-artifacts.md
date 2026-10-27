# Local generated artifacts

Keep new build and run output under `target/` or `artifacts/`; both are ignored.
Standalone crates' `target/` directories, Python environments and generated
diagnostic logs are also ignored.

The 2026-10-27 cleanup moved existing logs, log excerpts, screenshots, QMP
transcripts, linker maps and QEMU source-inventory archives into
`artifacts/cleanup-2026-10-27/`, preserving their repository-relative paths.
`manifest.json` in that local archive records each file's original path, size,
SHA-256 and whether it was previously tracked. No archived contents were deleted.

Historical evidence documents and checksum manifests still use their original
paths. To inspect an archived file, prepend `artifacts/cleanup-2026-10-27/` to
that path. To check an old evidence bundle with its original tools, copy the
needed archived files back to their original locations first. Regenerated
diagnostics at those locations remain ignored.

Evidence directories are not ignored wholesale: they also contain reproduction
scripts, source fixtures, dependency manifests, hash pins and required firmware
inputs. Those remain in place and visible to Git, along with audits and written
results. Do not ignore all binary files or archives: some are build inputs.

The local QEMU session and its launcher remain in `target/local-qemu/`.
