# ADR0076: Genuine browser archive group and image-owned resources

Status: implemented build/ownership preparation; browser activation and guest acceptance pending.

## Decision

`test-browser` includes the existing native C++ runtime feature, but selects its
own immutable `ALUMINOS_BROWSER_INPUTS` directory. The build script links the
recorded 76 archives inside one group and the real allocator bridge after that
group. It roots the genuine browser entry API and upstream thread helper, not
the small AK/URL demonstration entry. The existing 12-archive Cxx path remains.
Provisioning and resource provenance follow ADR0072 and ADR0075.

Copy the provisioned resource tar into build output and embed those exact bytes
in kernel read-only image storage. Before takeover, `boot_launch::capture`
requires a unique `aluminos-browser-resources-v1` module and compares its entire
content against the image copy. Its private token retains only the image copy;
it does not retain a bootloader module pointer. This is content authentication
against the trusted pinned build, not an independent signature verifier.

This deliberately duplicates roughly 6.6 MB on boot media and leaves the loader's
module allocation reserved under the existing boot-memory policy. In exchange,
resource retention uses the already-owned, immutable kernel image mapping and
requires no new early allocator, arbitrary mapping, or module lifetime promise.
The resource bytes are available for bounded parsing and atomic filesystem import
after heap initialization. No resource has been installed into the browser's
filesystem merely by validating this token.

## Verification

Only Spark2 executed checks, in `/tmp/aluminos-browser-build`:

- Build-script regression first failed because the old script required Cxx inputs.
- Browser 76-archive group, real entry/helper roots, bridge placement, and copied
  resource output passed; the existing Cxx group remained 12 archives.
- Resource-token regression failed with missing production module, then passed
  exact-match, changed-content, and truncated-content cases against that module.

Logs: `tests/browser-build/evidence/`. The build-script fixtures intentionally use
synthetic archive files: they test emitted linker arguments, not archive validity
or a kernel link. ADR0072 separately records provisioning all genuine pinned
inputs. No local tests, guest runs, or full browser link occurred in this tranche.
Production resource-token code adds no unsafe code.

## Remaining gates

Wire the actual browser owner, file resources, VM and thread activation, then
strictly link and boot the genuine engine. `test-browser` must never be accepted
from the old Cxx marker or existing two-panel capture; the explicit harness gate
remains unavailable until actual browser rendering/input evidence is implemented.
Review this source boundary alongside the complete activation before guest use.

## Combined Rust preparation

Parent added optional browser queue/service, HTTP and thread-runtime dependencies
under `test-browser`, with isolated personality crates explicitly excluded from
the root workspace. Spark2 regenerated the lock offline: only four local packages
and their new kernel edges were added; no registry version changed.

The real browser feature's x86 object compilation first failed because the
existing Host presentation method was available only under `test-input`. Its
unchanged body is now also exposed for `test-browser`. The affected actual
production compilation then passed (6.74 s), using the genuine frozen browser
input directory, rebuilt core/alloc and `-Zno-link --emit=obj`.
`tests/browser-build/evidence/present-red.log` and `browser-object.log` retain both
results. This is not a final C++ link: browser activation is still under separate
implementation, and the previous Cxx startup is not a substitute for it.

## First strict link attempts

The first actual browser link invocation found a build-script rebuild defect:
`fs::copy` preserves the frozen tar's read-only mode, so overwriting the same
OUT_DIR inode failed with PermissionDenied. A focused repeated-build regression
reproduced it. The script now removes only its own prior retained output before
copying the immutable input; the repeated-build check passes. Existing frozen
inputs are never chmod'ed or mutated.

The next strict link reached the genuine full engine and failed only on libc++
`__start___lcxx_override` / `__stop___lcxx_override`. These are real linker-section
bounds required by the retained nothrow allocation implementation, not missing
native service exports. Both failures remain under
`tests/browser-build/evidence/link/`; the linker correction is separate work.
