// Diagnostic only; called INSIDE the existing Window capture listener.
// Retain scalar rows only, never Events, DOM nodes, callbacks or timers.
const rows: unknown[][] = []
let overflow = false
export function recordKey(event: KeyboardEvent) {
  if (rows.length === 16) { overflow = true; return }
  const node = event.target as Node | null
  rows.push([String(event.key).slice(0,32),event.ctrlKey,event.altKey,event.metaKey,event.shiftKey,
    node?.nodeName?.slice(0,32) ?? null,!!node?.isConnected,event.defaultPrevented])
}
export function keySnapshot(): never {
  const active = document.activeElement
  throw 'DERP-KEY-SNAPSHOT '+JSON.stringify({overflow,rows,active:active ?
    [active.nodeName.slice(0,32),active.isConnected,active.id.slice(0,64),active.getAttribute('contenteditable')?.slice(0,32) ?? null] : null})
}
