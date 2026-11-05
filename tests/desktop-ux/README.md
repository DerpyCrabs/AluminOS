# Desktop integration checks

Use the current Ladybird build and deployment instructions in
[the port README](../../toolchains/cxx/current/README.md). Build and run on Mind
or Spark; the personal desktop is for editing, syncing and Git only.

The A2000 entry is `scripts/remote.sh run --target x86_64 --case browser-nvidia`.
It consumes an authenticated `ALUMINOS_VFIO_ESP`, not a build-time engine selector.
Use `ALUMINOS_VFIO_DRAG_SECONDS=6` for the short startup and movement check.
The timeout bounds missing evidence; it is not an observation delay. Images built
with `ALUMINOS_MESA_STOP=1` currently schedule shutdown 60 seconds after browser
startup and allow 10 seconds to drain, so their launch bound must also include boot.

## What the checks establish

- `frame_layout.py` consumes complete presented layouts. Requested geometry is
  not proof of what reached the output.
- `scanout_drag.py` starts from the captured layout sequence, checks horizontal
  movement and return, and retains per-presentation timing. Startup layouts
  before that sequence do not belong to the drag interval.
- `gpu_samples.py` separates CPU submission time, GPU timestamps and display
  retirement. Outputs have independent frame sequences and clocks.
- Current-engine startup capture is an immutable GPU readback after shell
  publication. It is not a CPU-oracle comparison or proof that page loading is
  complete. Inspect the final readback to assess the loaded page.
- `browser_scroll.py`, `browser_animation.py` and `window_lifecycle.py` qualify
  their particular interactions only when enabled and completed.
- Final GPU shutdown requires producer retirement, device teardown and a live
  native owner afterwards. An intermediate capture does not prove shutdown.

Read `target/remote-evidence/<runner>/latest.json` and its final report before
repeating a guest. `outcome.json` records host validation; a guest marker alone
is insufficient. Keep failed runs and raw traces under ignored `target/`.
Physical monitor correctness and sustained 120 FPS require separate evidence.

## Remaining application coverage

`flow.py` and its stage validators cover application actions, files, clipboard,
media and lifecycle. Their historical results do not qualify the current engine:
application profile descriptors and editor/IME integration are still migrating.
The former January ShellView extraction tests were removed with that implementation.
Current view configuration, hidden documents and retirement are exercised by
`toolchains/cxx/current/fixtures/browser.cpp`; GPU lease and chrome geometry tests
live in `ui/scene/tests/gpu.rs` and `ui/desktop/tests/gpu_content.rs`.

Earlier measurements and instructions are retained in Git history. They are not
current deployment recipes or claims about this engine revision.
