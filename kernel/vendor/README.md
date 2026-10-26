# Unwinding runtime provenance

`unwinding-0.2.10/` is the crates.io source archive for **unwinding 0.2.10**,
MIT OR Apache-2.0 (both license files retained).

- Upstream: https://github.com/nbdd0121/unwinding
- Tag: `v0.2.10`
- Revision: `0e2de8fb536b1ca42066024609f58d708cf80e69`
- Archive: https://static.crates.io/crates/unwinding/unwinding-0.2.10.crate
- Original archive SHA-256: `4b134ada16dda9e435abe2a6d76a01d497bc60707357845a15f9b0ed42dc88ce`

The archive's `.cargo_vcs_info.json` and upstream tag agree on the revision.
The only change from that archive is in `src/util.rs`:

```diff
-    core::intrinsics::abort();
+    core::intrinsics::abort_immediate();
```

Required because nightly-2026-10-26 removed the former intrinsic. Both native
kernel targets failed compilation before this change and linked after it.
The workspace `[patch.crates-io]` selects this local source; the kernel still
requires exactly `=0.2.10`. Cargo.lock therefore does not carry a registry
checksum for the patched package: the original archive checksum above plus
this explicit diff define the source trust boundary. `gimli 0.34.0` remains a
registry dependency with its checksum in Cargo.lock.

The selected features are `unwinder`, `fde-static`, `personality`, `panic`, and
`dwarf-expr`, with default features disabled. No libc, dynamic FDE registry,
upstream panic handler, or system allocator is enabled. This directory is an
explicit third-party unsafe runtime quarantine, not permission to introduce
unsafe code into ordinary native component crates. See ADR 0009.
