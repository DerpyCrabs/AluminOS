export interface Rect { readonly x: number; readonly y: number; readonly width: number; readonly height: number }
export interface WindowRecord {
  readonly id: string; readonly viewId: string; readonly title: string; readonly url: string
  readonly bounds: Rect; readonly role: 'browser' | 'application'; readonly closing: boolean
  readonly canGoBack?: boolean; readonly canGoForward?: boolean
}
export interface ShellState {
  readonly revision: string; readonly layoutRevision: string; readonly output: { readonly width: number; readonly height: number }
  readonly focused: string | null; readonly windows: readonly WindowRecord[]
}
export interface ShellBridge {
  snapshot(): ShellState
  commitFrame(layoutRevision: string, regions: readonly (Rect & { readonly target?: number })[]): boolean
  createBrowser(url: string): boolean
  openApplication(application: 'derp'): boolean
  navigate(id: string, url: string): boolean
  back(id: string): boolean
  forward(id: string): boolean
  reload(id: string): boolean
  focus(id: string): boolean
  setBounds(id: string, x: number, y: number, width: number, height: number): boolean
  close(id: string): boolean
}
export const TITLE_HEIGHT = 36
export const PANEL_HEIGHT = 40
export const MIN_WIDTH = 240
export const MIN_HEIGHT = 120

// Task buttons keep first-observed order; chrome keeps the native stack order.
export function taskWindows(previous: readonly WindowRecord[], current: readonly WindowRecord[]): readonly WindowRecord[] {
  const live = new Map(current.map(item => [item.id, item]))
  const ordered: WindowRecord[] = []
  for (const item of previous) {
    const next = live.get(item.id)
    if (next) { ordered.push(next); live.delete(item.id) }
  }
  ordered.push(...live.values())
  return ordered
}

// Native browser textures are below the transparent shell overlay. Cover only
// desktop pixels: an opaque full-output CSS background would hide every view.
export function subtract(rect: Rect, holes: readonly Rect[]): Rect[] {
  let parts = [rect]
  for (const hole of holes) {
    const next: Rect[] = []
    for (const p of parts) {
      const left = Math.max(p.x, hole.x), top = Math.max(p.y, hole.y)
      const right = Math.min(p.x + p.width, hole.x + hole.width)
      const bottom = Math.min(p.y + p.height, hole.y + hole.height)
      if (left >= right || top >= bottom) { next.push(p); continue }
      if (top > p.y) next.push({ ...p, height: top - p.y })
      if (bottom < p.y + p.height) next.push({ ...p, y: bottom, height: p.y + p.height - bottom })
      if (left > p.x) next.push({ x: p.x, y: top, width: left - p.x, height: bottom - top })
      if (right < p.x + p.width) next.push({ x: right, y: top, width: p.x + p.width - right, height: bottom - top })
    }
    parts = next
  }
  return parts
}
export function desktopRegions(state: ShellState): Rect[] {
  return subtract({ x: 0, y: 0, ...state.output }, state.windows.map(w => ({
    x: w.bounds.x, y: w.bounds.y + TITLE_HEIGHT,
    width: w.bounds.width, height: Math.max(0, w.bounds.height - TITLE_HEIGHT),
  })))
}
export function visibleChrome(state: ShellState, index: number, rect: Rect): Rect[] {
  return subtract(rect, state.windows.slice(index + 1).map(w => w.bounds))
}
export function gestureBounds(initial: Rect, dx: number, dy: number, resize: boolean, output: ShellState['output']): Rect {
  if (resize) return { ...initial,
    width: Math.min(Math.max(Math.min(MIN_WIDTH, output.width), initial.width + dx), Math.max(1, output.width - initial.x)),
    height: Math.min(Math.max(Math.min(MIN_HEIGHT, output.height), initial.height + dy), Math.max(1, output.height - initial.y)),
  }
  return { ...initial,
    x: Math.max(0, Math.min(initial.x + dx, Math.max(0, output.width - initial.width))),
    y: Math.max(Math.min(PANEL_HEIGHT, Math.max(0, output.height - initial.height)),
      Math.min(initial.y + dy, Math.max(0, output.height - initial.height))),
  }
}
