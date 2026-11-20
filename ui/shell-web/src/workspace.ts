import { PANEL_HEIGHT, TITLE_HEIGHT, type Rect, type ShellState, type WindowRecord } from './model.ts'

export function sameBounds(a: Rect, b: Rect): boolean {
  return a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height
}
type Output = ShellState['output'] & { readonly x?: number; readonly y?: number }
export function outputFor(bounds: Rect, state: ShellState): Rect {
  const outputs = state.outputs?.length ? state.outputs : [{ x: 0, y: 0, ...state.output }]
  let selected = outputs[0], best = -1, distance = Infinity
  for (const output of outputs) {
    const width = Math.max(0, Math.min(output.x + output.width, bounds.x + bounds.width) - Math.max(output.x, bounds.x))
    const height = Math.max(0, Math.min(output.y + output.height, bounds.y + bounds.height) - Math.max(output.y, bounds.y))
    const dx = bounds.x - Math.max(output.x, Math.min(bounds.x, output.x + output.width - 1))
    const dy = bounds.y - Math.max(output.y, Math.min(bounds.y, output.y + output.height - 1))
    const area = width * height, nextDistance = dx * dx + dy * dy
    if (area > best || (area === 0 && best === 0 && nextDistance < distance)) { selected = output; best = area; distance = nextDistance }
  }
  return selected
}
export function usableBounds(output: Output): Rect {
  return { x: output.x ?? 0, y: (output.y ?? 0) + PANEL_HEIGHT, width: output.width, height: output.height - PANEL_HEIGHT }
}
export function moveToOutput(bounds: Rect, source: Rect, target: Rect): Rect {
  if (sameBounds(bounds, usableBounds(source))) return usableBounds(target)
  return fitBounds({ ...bounds, x: target.x + bounds.x - source.x, y: target.y + bounds.y - source.y }, target)
}
export function fitBounds(bounds: Rect, output: Output): Rect {
  const area = usableBounds(output), width = Math.min(bounds.width, area.width), height = Math.min(bounds.height, area.height)
  return { x: Math.max(area.x, Math.min(bounds.x, area.x + area.width - width)),
    y: Math.max(area.y, Math.min(bounds.y, area.y + area.height - height)), width, height }
}
// Equal columns with complete titles and positive bodies. Remainders are
// distributed through integer edges so no output pixels fall into gaps.
export function tileBounds(windows: readonly WindowRecord[], output: Output): Rect[] {
  if (!windows.length) return []
  const area = usableBounds(output)
  const columns = Math.min(windows.length, Math.max(1, Math.ceil(Math.sqrt(windows.length * area.width / area.height))))
  const rows = Math.ceil(windows.length / columns)
  if (Math.floor(area.width / columns) < 1 || Math.floor(area.height / rows) <= TITLE_HEIGHT) throw new Error('The output is too small to tile these windows')
  return windows.map((_, index) => {
    const row = Math.floor(index / columns), count = Math.min(columns, windows.length - row * columns), column = index % columns
    const x = area.x + Math.floor(area.width * column / count), right = area.x + Math.floor(area.width * (column + 1) / count)
    const y = area.y + Math.floor(area.height * row / rows), bottom = area.y + Math.floor(area.height * (row + 1) / rows)
    return { x, y, width: right - x, height: bottom - y }
  })
}

// Only restore preferences live here. Native snapshots remain authoritative for
// all geometry, stacking and lifecycle. Failed requests never consume history.
export class WorkspaceLayout {
  private maximized = new Map<string, Rect>()
  private floating = new Map<string, Rect>()
  private tiled = new Map<string, Rect>()
  reconcile(state: ShellState) {
    const live = new Set(state.windows.map(w => w.id))
    for (const map of [this.maximized, this.floating, this.tiled]) for (const id of map.keys()) if (!live.has(id)) map.delete(id)
  }
  isMaximized(item: WindowRecord, output: Output): boolean { return sameBounds(item.bounds, usableBounds(output)) }
  hasFloating(): boolean { return this.floating.size > 0 }
  maximize(item: WindowRecord, output: Output, apply: (bounds: Rect) => void) {
    if (item.closing) return
    if (this.isMaximized(item, output)) {
      const previous = this.maximized.get(item.id) ?? { x: (output.x ?? 0) + Math.floor(output.width / 8), y: (output.y ?? 0) + PANEL_HEIGHT + Math.floor((output.height - PANEL_HEIGHT) / 8), width: Math.max(1, Math.floor(output.width * 3 / 4)), height: Math.max(TITLE_HEIGHT + 1, Math.floor((output.height - PANEL_HEIGHT) * 3 / 4)) }
      apply(fitBounds(previous, output)); this.maximized.delete(item.id)
    } else {
      const previous = item.bounds
      apply(usableBounds(output)); this.maximized.set(item.id, previous)
    }
  }
  tile(state: ShellState, apply: (id: string, bounds: Rect) => void) {
    const windows = state.windows.filter(w => !w.closing)
    const groups = new Map<Rect, WindowRecord[]>()
    // outputFor returns the native monitor object, so grouping preserves identity.
    const normalized = { ...state, outputs: state.outputs?.length ? state.outputs : [{ x: 0, y: 0, ...state.output }] }
    for (const item of windows) { const output = outputFor(item.bounds, normalized); const group = groups.get(output) ?? []; group.push(item); groups.set(output, group) }
    const placements = new Map<string, Rect>()
    for (const [output, group] of groups) tileBounds(group, output).forEach((bounds, i) => placements.set(group[i].id, bounds))
    const bounds = windows.map(item => placements.get(item.id)!)
    windows.forEach((item, index) => {
      apply(item.id, bounds[index])
      // Retiling after a new window or output mode preserves the original
      // floating position unless the user has explicitly moved that window.
      if (!this.floating.has(item.id) || !sameBounds(item.bounds, this.tiled.get(item.id) ?? item.bounds)) this.floating.set(item.id, item.bounds)
      this.tiled.set(item.id, bounds[index])
    })
  }
  restore(state: ShellState, apply: (id: string, bounds: Rect) => void) {
    for (const item of state.windows) {
      const previous = this.floating.get(item.id)
      if (!previous || item.closing) continue
      apply(item.id, fitBounds(previous, outputFor(previous, state))); this.floating.delete(item.id); this.tiled.delete(item.id)
    }
  }
}
