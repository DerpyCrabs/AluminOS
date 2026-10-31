import { PANEL_HEIGHT, TITLE_HEIGHT, type Rect, type ShellState, type WindowRecord } from './model.ts'

export function sameBounds(a: Rect, b: Rect): boolean {
  return a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height
}
export function usableBounds(output: ShellState['output']): Rect {
  return { x: 0, y: PANEL_HEIGHT, width: output.width, height: output.height - PANEL_HEIGHT }
}
export function fitBounds(bounds: Rect, output: ShellState['output']): Rect {
  const width = Math.min(bounds.width, output.width), height = Math.min(bounds.height, output.height - PANEL_HEIGHT)
  return { x: Math.max(0, Math.min(bounds.x, output.width - width)),
    y: Math.max(PANEL_HEIGHT, Math.min(bounds.y, output.height - height)), width, height }
}
// Equal columns with complete titles and positive bodies. Remainders are
// distributed through integer edges so no output pixels fall into gaps.
export function tileBounds(windows: readonly WindowRecord[], output: ShellState['output']): Rect[] {
  if (!windows.length) return []
  const area = usableBounds(output)
  const columns = Math.min(windows.length, Math.max(1, Math.ceil(Math.sqrt(windows.length * area.width / area.height))))
  const rows = Math.ceil(windows.length / columns)
  if (Math.floor(area.width / columns) < 1 || Math.floor(area.height / rows) <= TITLE_HEIGHT) throw new Error('The output is too small to tile these windows')
  return windows.map((_, index) => {
    const row = Math.floor(index / columns), count = Math.min(columns, windows.length - row * columns), column = index % columns
    const x = Math.floor(area.width * column / count), right = Math.floor(area.width * (column + 1) / count)
    const y = PANEL_HEIGHT + Math.floor(area.height * row / rows), bottom = PANEL_HEIGHT + Math.floor(area.height * (row + 1) / rows)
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
  isMaximized(item: WindowRecord, output: ShellState['output']): boolean { return sameBounds(item.bounds, usableBounds(output)) }
  hasFloating(): boolean { return this.floating.size > 0 }
  maximize(item: WindowRecord, output: ShellState['output'], apply: (bounds: Rect) => void) {
    if (item.closing) return
    if (this.isMaximized(item, output)) {
      const previous = this.maximized.get(item.id) ?? { x: Math.floor(output.width / 8), y: PANEL_HEIGHT + Math.floor((output.height - PANEL_HEIGHT) / 8), width: Math.max(1, Math.floor(output.width * 3 / 4)), height: Math.max(TITLE_HEIGHT + 1, Math.floor((output.height - PANEL_HEIGHT) * 3 / 4)) }
      apply(fitBounds(previous, output)); this.maximized.delete(item.id)
    } else {
      const previous = item.bounds
      apply(usableBounds(output)); this.maximized.set(item.id, previous)
    }
  }
  tile(state: ShellState, apply: (id: string, bounds: Rect) => void) {
    const windows = state.windows.filter(w => !w.closing), bounds = tileBounds(windows, state.output)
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
      apply(item.id, fitBounds(previous, state.output)); this.floating.delete(item.id); this.tiled.delete(item.id)
    }
  }
}
