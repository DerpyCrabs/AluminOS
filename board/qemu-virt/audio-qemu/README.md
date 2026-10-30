# Private ARM PCM_INFO completion correction

QEMU8.2.2's PCM_INFO handler fills the response's stream-info bytes, but the
common dispatcher publishes only sizeof(status) as used length. The strict
guest driver correctly rejects this short completion. The patch returns the
actual written count for success and the status size for every error. It does
not change media samples, callbacks or timing.

Base read-only source on spark1: `/home/crab/qemu-arm-net/src/qemu-8.2.2+ds`.
That tree already contains the separately recorded modern network RX correction;
the audio build disables slirp, has no NIC, and changes only virtio-snd.c.
Pre-patch virtio-snd.c SHA256:
`2719223e949cd52e00eaf35899b179570aa17624396700657b05dd57a933d75c`.
Full source hashes and build configuration are archived per build under proof/.

Reproduce on spark1 from this checkout:

```
bash board/qemu-virt/audio-qemu/build.sh "$PWD/target/audio-qemu-new" \
  "$HOME/qemu-arm-net/src/qemu-8.2.2+ds"
```

The helper copies source to a new output tree, applies with zero fuzz and runs
ninja with two jobs. It reuses existing private meson/ninja/sysroot read-only.
No global tool, source, service or cache is replaced. Two failed provisioning
attempts remain in target/audio-qemu{,-2}; the successful build is
`target/audio-qemu-3`. WAV is a built-in QEMU backend, not an audio-drv-list value.

Recorded successful binary SHA256:
`cc0d959b6f607a5d0fd92eb5fd99c2bc15d1b2633d31c527438f786e1d7ebc1f`.
Build paths/debug metadata can affect binary identity; a different build needs
review and an explicit pin update, never a hash bypass. Set
`ALUMINOS_AUDIO_QEMU=$PWD/target/audio-qemu-3/build/qemu-system-aarch64` for the
recorded artifact before `cargo xtask run --target aarch64 --case audio`.
