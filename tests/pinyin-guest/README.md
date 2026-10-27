# Physical pinyin and native editor clipboard evidence

Reproduce on the approved x86 runner:

```sh
./scripts/remote.sh test --target x86_64 --case text --timeout 180
```

Focused Spark3 checkout: `pinyin-guest.vc2hszRP`, nightly-2026-10-26, eight jobs.
`evidence/pinyin-shortcut-red.log` reproduces the absent physical shortcut.
`shortcut-green.log` records seven editor tests; `state-green.log` exercises the
actual kernel text State. `qmp-first-failure.log` preserves the overlapping
mode-label/text-checker defect. `qmp-final.log` records all three focused harness
tests passing after the checker regions were separated.

The guest retains Latin acute composition, then switches with Ctrl+Space, types
nihao, captures uncommitted preedit, commits 你好 using Space, and copies the
mixed document café 你好 between native editors. Forty-six acknowledged commands
and four real capture barriers are required. Mode labels and actual glyphs are
visually inspected in addition to serial state and pixel checks.

This proves neither terminal/browser cross-application clipboard nor a complete
pinyin dictionary. No ARM build or guest run is part of this tranche. Existing
unsafe ceilings and architecture boundaries remain unchanged. See ADR0090.

## Actual x86 result

Spark2 checkout `run.n891p2td`; invocation `run-1793075037640215196-4085911`;
guest `x86_64-text-1793075051361308806-4085911`. The complete wrapper exited 0.
Kernel SHA256: `2bd36324106104b0e1cb191caa5e182e1f6585825f69bbe2f605a18a1d614586`.
The guest result is `Ok(Pass)`, exit 0, no timeout, 46 acknowledged commands,
all four checked captures, and acknowledged host-QMP quit. Boot-state, takeover,
filesystem, component, runtime, ACPI and PCI checks also pass in the retained log.
The focused harness includes 7 editor, 12 Interaction, 5 font, 1 actual State and
3 QMP tests; the policy and deterministic font input checks pass.

All nine changed production/test/checker inputs match the immutable guest source
manifest (`evidence/source-identity.json`). Documentation/evidence was completed
after the run. Full original artifacts remain under
`target/remote-evidence/spark-2/run.n891p2td/` and on the retained remote checkout.
`capture-sha256.txt` identifies original PPMs; PNGs are lossless inspection copies.
All four were viewed: blue Latin labels and blank editors; acute preedit;
green Pinyin label with underlined nihao; final selected café 你好 and the same
pasted text with destination caret. The Chinese fallback is intentionally a
scaled bitmap; no smooth vector-font quality claim is made.

No additional guest rerun was needed after the successful snapshot. No independent
review was run for this tranche; broader goal acceptance remains open.
