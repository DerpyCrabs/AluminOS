# Native TLS source follow-up R2 — 2026-10-26

Disposition: **TLS-1 fixed; finite source approval of the correction. No remaining
consequential blocker found in this follow-up scope.** This closes the high-priority
wrapper finding in `2026-10-26-native-tls-source.md`; it does not approve root/guest
integration, HTTPS/browser acceptance, ClockProof/ADR0053, or constitute a full
cryptographic audit. Earlier conditional entropy and boot-parser conclusions remain
conditional. Only this report was written. No tests, builds, VMs, agents or source
edits were performed.

## Correction and invariants

Reviewed current `services/tls/src/lib.rs`, the complete saved `fix.patch`, regression
source, saved logs and fingerprints, ADR0050's correction appendix, manifests and
target flags. Read the cached pinned Rustls 0.23.46 unbuffered dispatcher, deframer,
and write/close APIs to independently check the changed behavior.

`Client::drive` now supplies `self.incoming` on every parser call, including write
and close. Reversing the single saved hunk **in memory** reconstructs exactly the
prior audited library SHA-256
`98a088399d101670f64abe402cf0727983c33cdcd66d634bcb245e13fd085048`.
Thus the patch accounts for the entire production-library difference, not merely
an illustrative subset. The crypto source fingerprints remain identical to R1.

- **Retained input and record accounting:** Rustls's handshake deframer initializes
  progress from its retained `outer_discard`; `process_more_input` begins at that
  processed offset. Keeping the real buffer preserves the already-decrypted
  handshake fragments and their offsets. It neither re-decrypts that prefix nor
  discards it prematurely. The wrapper still removes only `status.discard` plus
  per-record discard after handling each state and before the next invocation.
  An incomplete ordinary record remains available for later input as well.
- **Plaintext:** the unbuffered dispatcher yields pending `ReadTraffic` before
  reaching `WriteTraffic`, and the wrapper drains and copies its records before
  continuing. A successful connected `advance` has exhausted available application
  plaintext and complete processable input. Write/close append no input. Revisiting
  the incomplete tail therefore cannot newly produce application plaintext that
  their ciphertext-only APIs would silently drop. After authenticated peer close,
  Rustls guarantees no further `ReadTraffic`. The fix needs no extra plaintext queue.
- **Ciphertext, nonce and order:** the patch changes no encoder, encryptor, key
  schedule, sequence counter, output append, or transmit acknowledgement. Encoded
  protocol output is appended before the eventual application write/close output;
  the loop stops after that write/close action. Preserving deframer progress avoids
  replaying a consumed record. No new ciphertext loss, duplicate record, nonce
  reuse or output reordering mechanism was found. The existing caller obligation
  remains: send returned ciphertext exactly once and in order, retain send offsets
  through backpressure, and abort on loss instead of re-encrypting.
- **Terminal state and ownership:** preflight write rejection still returns the
  original allocation without touching the parser. Parser/limit failures still
  set `Failed` and clear retained input; they do not permit reuse. Local close
  remains `Closing` until authenticated peer close, and cannot make raw EOF clean.
  The correction adds no terminal-state transition or retry path. No new terminal
  defect was found in the affected interleavings.

## Saved evidence and its limits

All ten entries in `evidence/tls-1/local-source.sha256` match current bytes.
The runner manifest matches the local manifest with exactly `\n[workspace]\n`
appended; the other nine runner fingerprints match their local counterparts.
This accounts for the isolated runner setup despite current parent-workspace
membership. These are retained author-run records, not reviewer-executed tests or
independent attestation of the remote runner.

`red-fragmented.log` records two NewSessionTicket interleavings panicking at the
same out-of-range offset (49 into an empty slice), with four other cases passing.
`green-fragmented.log` records all six passing; `green-existing.log` records the
original 13 passing; `x86-fragmented.log` records successful release library
compilation. `commands.txt` supplies the locked commands, target, flags and exits.
The red library fingerprint matches the reconstructed R1 source. The red test
fingerprint differs from the final test fingerprint; ADR0050 attributes this to
rustfmt. The original red test bytes are not retained here, so that formatting-only
claim was not independently byte-verified. This does not obstruct source closure
of the reproduced defect.

The current fixture uses a real Rustls/ring server with `max_fragment_size =
Some(32)` and pending NewSessionTickets. It delivers one whole ticket-fragment
record, interleaves empty/nonempty write or close, and then supplies the remaining
records and application data. Assertions cover exact response bytes, request
bytes, continued writes, rejected allocation identity, authenticated close and
clean EOF. Separate application and KeyUpdate cases split an ordinary TLS record;
they are not evidence for KeyUpdate messages fragmented across complete records.
Together with the source invariant, these are adequate finite regression evidence
for TLS-1, not exhaustive protocol/nonce-boundary testing.

## Boundaries preserved

The parent manifest includes `services/tls`; its standalone `[workspace]` is absent.
Root x86 flags now include all three software-backend cfgs while retaining kernel
flags, and SHA-256 retains `force-soft`. This addresses the prior configuration
placement prerequisite in source only. The saved isolated build does not establish
root feature unification, root linking or guest execution. Those remain parent
integration work, including trusted current time/ClockProof under ADR0053.

The service still has crate-wide `forbid(unsafe_code)`. Exact first-party counts
remain **0 unsafe blocks / 0 unsafe functions / 0 unsafe impls / 0 asm invocations**
for each of `src/lib.rs`, all five `src/crypto/*.rs` files and
`tests/handshake.rs`. No dependency unsafe exemption or policy change is approved.
Entropy and boot-parser source hashes match R1; their trust and launch conditions
are neither weakened nor newly certified by this correction.

## Reviewed fingerprints

The complete current TLS source/configuration set is bound by the verified
`services/tls/evidence/tls-1/local-source.sha256`. Principal review anchors:

```text
7a854a4381a5818e0d24acbab7e68a9c54aa5545b1a305493f172b80b0f157b9  services/tls/src/lib.rs
e10f7bf72e6ae62c9521c472de258b54fb5cdfcf522a999355f9bd3fcac05771  services/tls/tests/handshake.rs
483db827c90785eddfbef6cd438f9a1211e90126132e631ab5e4b49b4962738a  services/tls/evidence/tls-1/fix.patch
da6d92822d1b631056322545f357a0fb4eaec678d7bdfd335aea9b2e47cdae33  services/tls/Cargo.toml
2d3d3e53e11e441d500d6f2b13414b844b0e6232a26a1930e5dfc730d6ae7aa8  .cargo/config.toml
```
