# Standalone reserve functional proposal

Status: **PLAN ONLY, not executable or released**. One reserve guest is proposed;
no eager repeat, build, performance claim, or default-policy change. Memory05,
Memory06, and corrected03 remain unqualified. Google close retirement remains an
open product failure; corrected03 cannot be requalified by this proposal.

The separately authorized [strict-stop source checkpoint](STRICT-STOP.md)
implements the proposed HOST contract. The frozen proposal below remains
unchanged; actual strict HOST and prepared-input admission still need review.

All proposal artifacts are on Spark1 under
`/home/crab/Projects/AluminOS-perf-20261031-t3-e47bbcd0/target/reserve-functional-plan01/`.
Generated manifests, audits, and the initial planning assertion failure are
retained there, outside the source diff.

| Artifact | SHA-256 |
| --- | --- |
| `plan.json` | `a4260529b265eedf7ed95f64edc85932bbaf21f7e17df4a964a00745b2203d44` |
| `fixture-mode-spec.json` | `e1556f38cc9e47282cd7662d38d9b32c6281dbd2a9381ec224a1f859260ac8ad` |
| `strict-stop-hunk-proposal.json` | `d8f7b51f740301964a4817abed150a4ba58f68226c5bb3cb64d568f18a95084a` |
| `input-audit.json` | `b8e201ac75fe7050f297274e4fa5f000d5f8c6430c1c7a4d9baff27fcbec361a` |

The proposed guest uses legacy idle, ARM/KVM, one vCPU, 8 GiB, initial
1920x1080, and all 11 existing workflow stages. Success requires every stage,
typed copy and move completion, unique guest POST/poll job identity, independent
HOST final job status, exact bytes, physical ACKs, current native body/overlay
and listing proofs, native window retirement, and owned-process cleanup.
Wrapper exit zero alone cannot qualify it.

## Separate guest and host sources

Reuse the existing reserve image without rebuilding:

| Input | Pin |
| --- | --- |
| GUEST commit | `6780c8d7358297207717488730fa2f9b1c1d53d2` |
| GUEST source manifest | `11601dfa05e7a19713e84498fe227effb4cef7dde471bf552dcd13010dd14516` |
| Kernel | `d7ff71ca73813607a7b2c1eed4238b34435393bc79dc430e9427123a2d189f95` |
| Native descriptor | `contextinitialized-reserve01@099cbabbc7f07d0a96641cfd5b506f145782b5bfb10b32cddfdb362ca2bf2f5d` |
| Actual native inputs | `2cc0149998816eda827d260b817bb92ab8edec82edd5ba6e2f8d9d298a64b685` |
| Current HOST commit | `a5fdd69e9181e7177209ad3f36735e5a7037228c` |
| Current HOST manifest | `6695917862971a504b693169344a40cd43223c3c30b0008acf2aed6395d3f1e1` |

The original image descriptor remains
`target/memory06-corrected03/build-reserve/image.json`. The HOST snapshot closes
the reviewed fresh listing, HTTP response latch, clipboard barrier, and fixture
admission helpers. Consumed helper hashes match the reviewed readiness source;
other current HOST changes are recorded explicitly in the audit. HOST and GUEST
are not claimed to be the same source.

## Exact opt-in source proposal, not implementation

Seal `strict_stop=true` in the new prepared plan and bind its exact hash; the
historical default and old pair continue behavior stay unchanged. No ambient
environment variable can enable the new mode.

* Perf-owned `Flow.event`, `wait`/`action`, `stage`/`run`: latch the first
  helper/admission/native/product/timeout failure or unhandled exception before
  unwinding. Send no further physical input. Preserve completed stages and mark
  all remaining required stages blocked, without invoking them. Whole-gate
  acceptance remains false.
* Perf-owned text/audio `finally` paths: latch the original exception before a
  close can run; skip guest-close input after failure. Cleanup stops on its first
  failed close and marks remaining native windows blocked.
* Parent/shared `arm.py` CLI/run-flow and Session startup/teardown: validate the
  sealed opt-in before children, carry one stop state, and cover preflight and
  unhandled exceptions with owned `try/finally`. Attempt the existing-peer,
  bounded three-second diagnostic once before owned quit/reap. Set the attempt
  flag before calling it. No peer means recorded unavailability, not a new QMP
  connection. Preserve primary, diagnostic, and teardown errors separately;
  secondary errors never mask the primary or prevent teardown.

Required source regressions cover unchanged default sequencing, zero input
after every failure class, blocked-stage noninvocation, finally/cleanup guards,
preflight failure, diagnostic failure/once-only behavior, missing peer, and
malformed/wrong-hash/ambient-only admission. These hunks require separate source
authorization and review. No arm, gateway, OS, Apps, GC, or retirement source was
changed in this checkpoint.

## Fresh fixture and TLS preparation still pending

The mode spec closes 77 files and 87 total paths from the untouched original
reserve donor. Future copies must be by value, with UID/GID 1000, regular files
and directories only, exact bytes/paths, immutable directories/backend 0500,
immutable data 0400, mutable library files 0600, and library/state directories
0700. Require effective read/write/traverse access, no mutable hardlinks, no
symlinks or foreign ownership, fresh empty state, and recorded actual device and
inode identities distinct from the donor. Reverify immediately before launch.
Predicted configuration hashes are not actual fixture admission receipts.

The fresh66 client entry remains
`fad0a97cfc6ce13a43be44738ca44099ed2a28d169b8942461e702fa5a1bcc9e`.
The proposal retains the backend, six payloads, shell assets, pinned runtime,
and existing kernel/native/resources. Fresh TLS is proposed through a new
by-value FAT/descriptor copy: only `https-root.der` and `https-nonce` may change
in prepared FAT members; the normal private launch copy may refresh `boot-time`.
Prove actual CA PEM/DER/FAT equality, certificate/key/hostname/validity, and nonce
closure. Existing boot-module source and TLS closure were audited read-only.

Actual strict HOST source, fresh inode/mode receipt, certificates, nonce, FAT,
and derived descriptor hashes are **PENDING**. No future execution root,
fixture/state, certificate, FAT, service, schema probe, build, or guest was
created. Preparation needs separate authorization, then review of actual pins
in a new prepared plan, then explicit release of one guest. No automatic retry
or second guest is proposed.
