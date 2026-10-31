// Diagnostic only: called by the EXISTING app close callback after the driver
// preserves pixels. Defining this function registers no callback or timer.
function schedulerSnapshot() {
  const trace = globalThis.__derpEffectTrace
  if (!trace) throw 'DERP-SCHED-SNAPSHOT missing trace'
  const counts = {}, timers = new Set(), dispatchers = new Set()
  for (const [kind, id] of trace.rows) {
    counts[kind] = (counts[kind] || 0) + 1
    if (['timeout-admit','micro-admit','immediate-admit'].includes(kind)) timers.add(id)
    if (['timeout-fire','timeout-cancel','micro-fire','micro-cancel','immediate-fire','immediate-cancel'].includes(kind)) timers.delete(id)
    if (kind === 'dispatch-arm') dispatchers.add(id)
    if (kind === 'dispatch-fire' || kind === 'dispatch-flush') dispatchers.delete(id)
  }
  const snapshot = { timerCallbacksObserved:trace.timerCallbacksObserved ?? true, overflow:trace.overflow || timers.size>32 || dispatchers.size>32, count:trace.rows.length, counts,
    timers:[...timers].slice(-32),dispatchers:[...dispatchers].slice(-32),tail:trace.rows.slice(-16) }
  // Existing synchronous-throw veto restores the previous native window phase.
  // This is a diagnostic rejection, not claimed host-save failure parity.
  throw 'DERP-SCHED-SNAPSHOT ' + JSON.stringify(snapshot)
}
