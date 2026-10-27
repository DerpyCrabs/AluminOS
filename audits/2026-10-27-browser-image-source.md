# Browser image preparation — independent source review

Date: 2026-10-27

Verdict: no consequential blocker found in the requested build-input,
image-resource ownership and harness preparation boundary. This is not approval
of browser activation, a successful native browser link, or guest acceptance.

## Scope and method

Read `toolchains/cxx/browser-inputs.py`, its lock and tests/evidence;
`kernel/build.rs` browser selection; `browser_resources.rs`; the browser gate in
`boot_launch.rs`; Cargo browser dependencies/exclusions; main module declarations;
the `Host::present_frame` cfg extension; ADR0072/0075/0076; and browser harness
changes in xtask main/memory_probe, remote.sh and tests/browser-harness. Compared
the provisioning and link arrangement with the existing native-inputs.py/Cxx
path. Inspected the existing image-section retention policy only to establish
the resource lifetime premise.

No builds, tests, VMs, implementation edits, subagents or commits were performed.
Only this audit was written. Ongoing browser_guest/thread fixes and older
personality implementation are excluded. The broad working-tree diff is not a
clean baseline for this narrow tranche; unrelated changes are not approved here.

## Reviewed guarantees

- The provisioner derives order from the recorded strict quit link command,
  requires unique paths matching the complete archive pin set, validates the
  coordinated quit provenance, and checks source and copied bytes. Relocation
  overrides preserve hashes. Duplicate/unsafe output basenames and output reuse
  fail. The retained manifest records 76 archives, one allocator bridge and one
  separate resource tar. Its resource size is 6,625,280 bytes; the resource lock
  has 77 entries. Entry and tar pins match ADR0072. These are recorded genuine
  inputs, not the synthetic files used by build-script contract tests.
- Explicit browser provisioning runs from the invocation's source snapshot
  before compilation. Cargo receives ALUMINOS_BROWSER_INPUTS; browser build.rs
  selects that directory, roots all eight browser entry functions and
  aluminos_libc_thread_enter_v1, retains the shared TCB/libc roots, emits 76
  archives in one group and allocator-bridge.o afterward, with --no-undefined.
  The separate Cxx branch keeps ALUMINOS_CXX_INPUTS, twelve archives and its
  existing native entry root. Browser dependencies are optional under
  test-browser, which includes test-cxx; the isolated crates are excluded from
  workspace membership as documented.
- Resource embedding copies the provisioned tar into OUT_DIR and includes it
  as immutable static image bytes. The existing x86 linker rodata segment and
  image-section ownership policy supply the intended read-only retention.
  Before takeover, capture requires exactly one module with the resource marker
  and compares its entire content to the embedded bytes. Missing, duplicate,
  truncated or different content cannot mint the launch resource proof.
  The resource token has a private constructor and returns only IMAGE_BYTES;
  neither it nor the enclosing launch token retains the module slice/address.
  Existing omission of module mappings therefore need not change. ADR0076
  explicitly accounts for media duplication and reserved loader allocation.
  Authentication alone does not parse/import the filesystem resources.
- The harness pins and checks the sole invocation-owned resource source before
  copying and checks the destination afterward, requires a read-only regular
  source, freezes the copy, adds the exact Limine marker/path, and includes it
  in the closed FAT inventory/hash with another prelaunch pin check. Browser
  uses the existing network launch/firmware/QEMU path and display resolution.
  Both entrypoints require explicit x86_64 selection. Browser is absent from
  ImageCase::ALL and has its own test-browser feature.
- Browser verdict selection unconditionally returns the unavailable-verifier
  error before the generic display classifier. Subsequent network checks only
  chain through that failure; the Cxx parser runs only for ImageCase::Cxx.
  Thus a CXX marker or old two-panel screenshot cannot produce browser
  acceptance. Diagnostic capture is not a browser verifier.

## Exact unsafe delta

The reviewed resource module explicitly forbids unsafe code. Browser additions
to provisioning, build.rs, the launch resource field/authentication/accessor,
Cargo/module wiring and harness add no unsafe block, unsafe function, raw-pointer
operation or lifetime extension. The presentation delta broadens its cfg from
test-input to test-input or test-browser; the body remains
`self.with(|s| s.active.present_display(frame))`, using existing Host admission.
The existing Limine request link-section attribute, launch platform unsafe call,
memory takeover and Cxx runtime contracts are pre-existing dependencies, not new
resource safety mechanisms. Excluded activation/thread code is not covered by
this statement.

## Evidence and limits

Read the saved provisioner red/green logs, manifest/provenance, build-script and
resource-token red/green logs, present-red.log/browser-object.log, and harness
red/green logs. Read-only SHA256 inspection found all entries in browser-build's
source.sha256 and browser-inputs' sources.sha256 matching current files; every
recorded provisioning provenance hash also matches its current repository input.
No remote binaries or archive payloads were independently rehashed in this review.

Saved build tests exercise emitted arguments with deliberately synthetic archive
files; resource tests exercise the production token with exact/changed/truncated
bytes. They do not execute Limine capture or prove linked segment permissions.
Uniqueness and before-takeover ordering were assessed from source. Harness logs
include the explicitly enabled real-resource positive test, negative resource
tests and existing host regressions; their fake QMP fixtures are not guest runs.

The saved compiler failure identifies missing present_frame; the subsequent log
ends successfully in 6.74 seconds. ADR0076 identifies that command as actual x86
object compilation using genuine inputs and -Zno-link --emit=obj. The output log
does not itself record the complete command/environment, so those details remain
the documented execution context, not independently reconstructed execution.
Likewise, the claim of only four local lock additions is tranche-relative: the
available Git diff includes earlier dependency work and cannot alone establish
that historical comparison.

Build.rs trusts the frozen provisioning directory; it is not a second archive
hash authenticator. Authenticity relies on the reviewed harness/provisioner and
trusted build inputs. Read-only file modes do not defend against a hostile build
owner replacing files. This is consistent with the stated trust boundary.

Remaining acceptance gates are the separately reviewed activation/resource import,
strict full browser linkage, and genuine rendered-browser/input verification.
Keep the explicit unavailable acceptance gate until that evidence exists.
