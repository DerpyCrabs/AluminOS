# Native Library guest qualification

`native_host.py` prepares and runs one ARM/KVM capsule with explicit kernel and
prepared-descriptor hashes. Preparation starts no guest. The standard xtask
freezer authenticates the candidate; the capsule checks the complete FAT set,
source manifest, kernel, launch contract, QEMU, firmware, ROM, slirp and fresh
VARS. An exclusive fsynced `run.claim` is created before clock or VM effects.
A crash consumes that capsule; its unchanged `prepared.json` cannot reopen it.
All executed repository helper modules/oracles are copied and hashed alongside
the harness, including the QMP helper's transitive firmware module.

The gate uses the normal finite primary input fixture, with no outside app
backend. It physically inspects/selects In AluminOS, launches a nonempty Library,
requires actual local HTTP receipts and feed-backed rendered Connected, reads
the original document, saves through the real editor, fully retires/reopens the
same app with a fresh view and request, and renders the real four-quadrant PNG.
Original text readiness uses the existing exact 29-byte glyph oracle. Each text
keydown/up, including Ctrl+A and Ctrl+S, waits for its exact adopted token's
successful completion. Saved/reopened pixels and receipts remain separate;
exact replacement content needs inspection and is never inferred from a draft.
Audio, full backend parity and GC stability are not qualified by this gate.

Before selection and after selection commits, the harness writes a capture
checkpoint and waits at most60 seconds for the agent's capture-hash-matched
inspection record. These host-only records inject no guest script. The first
confirms the enabled `In AluminOS` button at720,388; the second confirms the
rendered selection has committed with no switch pending. No user permission is
needed for these already authorized physical actions.

Spark3 raw preparation and controls stay under allocated `artifacts/derp/`:
`native-host01/` and `native-host02/` preserve earlier no-guest images/capsules;
`native-host-auth02.log` has six authentication/exclusive-claim/helper tests and
`native-host-oracle03.log` has five local receipt/feed/retirement/key controls.
Wrong-kernel and wrong-prepared-pin controls reject before guest effects.
Physical qualification is still pending; these component checks are not a pass.

A fresh `native-library02` fixture is provisioned by `prepare_media.py`, then
separately frozen in Library mode. Its manifest pin is
`82bd54d5eb40645ae9235b521afd26cacea21e4ea7c9399bd30c789f82d15008`;
`arm-notes.txt` is exactly `Derp ARM acceptance document\n` (29 bytes). Older
edited fixtures and failed append evidence remain untouched.
