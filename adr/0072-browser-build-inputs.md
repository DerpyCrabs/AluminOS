# ADR0072: immutable real-browser link inputs

Status: implemented and provisioned on Spark2; browser guest linkage pending.

The existing small Cxx image freezes twelve archives and its allocator bridge.
The browser needs the actual larger engine closure, including the corrected
AnonymousBuffer implementation and returning-quit adapter. Keep the accepted
small image's provisioning unchanged. `toolchains/cxx/browser-inputs.py` freezes
the exact recorded quit-variant link group: 76 archives, then the genuine mlibc
allocator bridge outside the group. It also freezes the existing 77-file USTAR
resource image separately; resources are not linker arguments.

Archive order comes from the retained strict-link command and must equal the
complete archive pin set. The entry and resource tar have explicit pins in
`browser-inputs.lock.json`; dependencies retain their original per-archive pins.
The script verifies the coordinated quit-layer provenance, validates all source
hashes before copying, rehashes each copy, records paths/sizes/hashes and makes
the result read-only. Missing, changed, duplicate or unsafe-basename inputs fail.
Output reuse fails rather than mutating an earlier experiment. Overrides relocate
the recorded entry root or bridge but never weaken hashes.

This deliberately copies approximately 406 MiB per build invocation. It avoids
depending on mutable remote engine build directories after freezing. No engine
rebuild, invented archive, unresolved-symbol suppression, or host library is
introduced. Future TLS/thread helper rebuilds must produce new explicit pins;
they must not silently replace this preserved closure.

`link-inputs.txt` lists all 76 archives followed by `allocator-bridge.o`.
The parent builder must emit the archives inside `--start-group/--end-group`,
then the bridge. `resources.tar` is an authenticated boot resource input whose
kernel parser and importer retain their separate validation/ownership duties.
These artifacts alone do not implement the eight still-pending VM/thread/Exit
imports or the ten native browser callbacks.

## Evidence

Spark2 `/tmp/aluminos-browser-inputs`: missing-script RED, two focused tests GREEN,
and real provisioning exit 0. The resulting set contains 77 linker inputs and
one resource archive. Hashes:

- Browser entry: `f9536753693cc3aaf5c781aaed62374ac038ee35c2e9b030abc4b9849739ac3b`.
- Resource tar: `113fa361647b353fddf55648e16510b2cadc6208c7e02634278efe2299edf7ed`.

Saved logs/manifests are in `tests/browser-inputs/evidence/`. This is build-input
verification, not a successful final browser link or execution. No local tests,
builds, QEMU, ARM target work or broad engine builds were performed.
