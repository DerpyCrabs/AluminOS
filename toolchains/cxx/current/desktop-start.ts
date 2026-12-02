// The OS grants this exact document its bindings after the initial load.
// Load EffectWeb after that grant, retaining the newest complete shell snapshot
// delivered while the application modules are loading.
let snapshot: string | undefined;
function remember(event: Event) {
  const payload = (event as CustomEvent<string>).detail;
  if (typeof payload === "string" && JSON.parse(payload).state?.frameRevision !== undefined)
    snapshot = payload;
}
document.addEventListener("derp-shell-state", remember);

async function start() {
  await import("./panel");
  document.removeEventListener("derp-shell-state", remember);
  if (snapshot !== undefined)
    document.dispatchEvent(new CustomEvent("derp-shell-state", {detail: snapshot}));
}

if (window.derpShellSend) void start();
else document.addEventListener("derp-shell-ready", () => void start(), {once: true});
