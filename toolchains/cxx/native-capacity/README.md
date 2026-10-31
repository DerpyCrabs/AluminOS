# First-party adapter capacity candidate

This separate x86 candidate inherits the exact `cpuvideo-x86-02` descriptor
`3af58c3580281c193fd8ec82c014fc0d55ba4da42ea7b8c9b3028588e5f84022`.
It replaces only `NativeView.cpp.o` in `liblagom-webview.a` and `entry.o` in
`libaluminos-browser-entry.a`. The latter retains compatibility-01's existing
`configure_web_compatibility()` initialization and unchanged ABI/header pins.

Literal source transformations remove first-party undo/redo eviction, the
edit-batch eight-element quota, input queue256 rejection, pump64 rejection,
and dimensions/URL8192 policy. Signed geometry and pointer-span checks remain.
There are no LibWeb, LibJS or Skia algorithm changes, link wrappers or SDK edits.
The inherited CPU-video Gfx delta remains authenticated through the parent.
Historical ABI header comments describe the old policy; headers/layout stay
byte-for-byte pinned and the new policy is recorded in the descriptor.

Cross-compilation and packaging use the authenticated SDK host. Run x86
executable controls on `mind` only; Sparks are ARM test runners. Historical
Spark x86 evidence remains archived.

```sh
python3 -B prepare.py SDK nativeview NEW_NATIVEVIEW
python3 -B prepare.py SDK entry NEW_ENTRY
# The following controls execute on mind, not on a Spark:
python3 -B test_package.py
python3 -B test_adapters.py SDK NEW_NATIVEVIEW NEW_ENTRY NEW_CONTROLS
python3 -B package.py package SDK CPUVIDEO_PARENT NEW_NATIVEVIEW NEW_ENTRY NEW_STORE/native-capacity-x86-01
python3 -B package.py freeze NEW_STORE/native-capacity-x86-01 PRINTED_DESCRIPTOR_SHA NEW_FREEZE
```

Preparation authenticates compiler4060, original sources, compile databases,
NativeView layout, interaction ABI and compatibility headers. It derives the
exact original compiler command and records the full invocation and ELF object.
Packaging accepts independently compiled objects only after the same checks.
Every output directory is new; original archives and SDK trees remain intact.
The package verifies every archive member's order and payload hash, including
duplicate occurrences, plus every unchanged input/archive/resource byte hash.

The self-contained descriptor binds the parent descriptor, source transformations,
compiler/commands, ELF hashes and before/after members. Freezing authenticates
that complete proof and copies all inputs plus evidence into a read-only bundle.
It does not grant acceptance or change the original/default selector.

Controls reject wrong input order/kinds, extra archive/member changes, duplicate
replacement members, dropped compatibility setup, changed literal transform
sites, wrong ELF machine/class/type and wrong target ABI. Actual-body fixtures
exercise128 undo/redo, nine edits,4096 retained ordered input events, signed
geometry and128 requested dispatches; old-source controls fail. These are model
ownership/queue tests, not claims of live DOM or guest interaction.
