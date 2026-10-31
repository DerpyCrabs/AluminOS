# Private x86 sound completion correction

This is the x86/Q35 source-base port of ADR0126's PCM_INFO used-length fix.
It changes only the length returned by that query and passed to virtqueue_push.
The native driver continues to require the full real response. No decoder,
browser algorithm, queue policy or system QEMU is replaced.

The authenticated network source inventory is 7300e2e26e07d1020d7923788b8b9eb35a73d9636f56e5fec6806528392e16af.
Its virtio-snd.c is 99a13ef25d0729dd46e9947dea12986598b5b9242422a052fb05214f22e7794d;
the older 8.2.2 base has three error returns rather than the ARM Ubuntu base's
four. The port preserves those branches and only returns the response length.
The whole compiled source inventory is compared, excluding VCS metadata and
path-bound Python bytecode. Exactly hw/audio/virtio-snd.c changes after patching.

`build.sh` uses an existing private Meson/Ninja/pkg-config environment, two jobs,
and a new ignored target directory. It never modifies the supplied source,
installs packages or changes personal services. It currently qualifies an ARM
host's x86/TCG artifact; final desktop-host KVM/artifact admission is root-owned.
Invoke it with NEW_OUTPUT, COPIED_SOURCE and PINNED_NETWORK_MANIFEST, setting
QEMU_AUDIO_X86_TOOLS and QEMU_AUDIO_X86_PKG_CONFIG to the existing private paths.

Actual dedicated Spark1 build:
`/home/crab/Projects/AluminOS-platform-x86-d72254c1/target/qemu-audio-x86-02/`.
Binary SHA256 is 659080b6827f0cba112618954d533136ecd5d978137196f3d1a64dcc8221b9d1.
Its proof directory retains full source inventories, build/configure logs,
configuration, binary identity and loader dependencies. The initial source
comparison failed on excluded submodule .git metadata; that failed directory
is retained as target/qemu-audio-x86. The original authenticated source manifest
remains unchanged. No actual sound/browser guest claim follows from this build;
new executable pin and launch admission require parent review.
