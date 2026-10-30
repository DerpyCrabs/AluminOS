# EffectWeb desktop shell

This is the UI-only Ladybird view's frontend. The native compositor retains
browser textures below a transparent shell surface; this app draws the panel,
launcher and 36px title decorations. It covers desktop pixels outside browser
body rectangles and clips lower chrome against upper native windows. It never
draws substitute browser content or invents successful native lifecycle changes.

`window.aluminosShell` supplies the typed `ShellBridge` in `src/model.ts`.
Window/view IDs and revisions are strings to preserve all 64 bits. After native
changes, the owner dispatches `aluminos-shell-state` outside its Desktop borrow;
the frontend rereads the immutable snapshot. Calls return whether an action was
accepted. Close/flush completion remains native; no state is removed optimistically.
Window order is bottom to top. Body input belongs to the browser; the shell view
receives panel/decorations input. Native and DOM gestures must share one owner.

Build with Node26/npm on an ARM runner:

```sh
python3 ui/shell-web/build.py
```

Dependencies, intermediate sources and production assets go under ignored
`target/shell-web/`; there is no source-tree node_modules or dist. The exact
EffectWeb0.15 runtime distribution matches the reference project's built runtime
at `63059f896401ad14179f814899977cd016246610`; compiler0.15 and Effect4.1 are pinned
in package-lock.json. The reference project is read-only.

ARM verification on spark-2 uses the dedicated root
`~/Projects/AluminOS-shell-web-parent`. Four geometry regressions verify exact
transparent regions, occlusion and reachable drag/resize bounds. One production
bundle DOM test verifies real rendered controls, native identity preservation,
launcher/focus/close dispatch and native-event-driven removal. The test uses a
mock native bridge in happy-dom, so it does not prove guest integration, browser
composition or Ladybird interaction. Those gates remain open until the embedding
track boots the actual shell profile. Coordinator logs are retained under
`target/shell-web/arm/`, including the pre-implementation geometry import failure.
