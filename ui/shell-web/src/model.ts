export interface Rect { readonly x: number; readonly y: number; readonly width: number; readonly height: number }
export interface WindowRecord {
  readonly id: string; readonly viewId: string; readonly title: string; readonly url: string
  readonly bounds: Rect; readonly role: 'browser' | 'application'; readonly closing: boolean
  readonly canGoBack?: boolean; readonly canGoForward?: boolean
}
export interface ShellState {
  readonly wifi?: readonly { ssid: string; bssid: string; channel: number; personal: boolean }[]
  readonly surfaceWindowId?: string | null
  readonly theme?: import('./theme').Theme
  readonly revision: string; readonly layoutRevision: string; readonly output: { readonly width: number; readonly height: number }
  readonly outputs?: readonly (Rect & { readonly displayId?: string; readonly refreshMilliHz?: number; readonly refreshOptions?: readonly number[] })[]
  readonly focused: string | null; readonly windows: readonly WindowRecord[]
}
export interface ShellBridge {
  selectRefresh?(output: number, rate: number): boolean
  connectWifi?(index: number, password: string): boolean
  snapshot(): ShellState
  setTheme(palette: string, mode: string): boolean
  commitFrame(layoutRevision: string, regions: readonly (Rect & { readonly target?: number })[]): boolean
  createBrowser(url: string): boolean
  openApplication(application: 'derp' | 'vkquake' | 'camera'): boolean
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

// Decoration pages always paint their own local viewport. Native composition
// alone clips against other windows and places these surfaces on the output.
export function decorationChrome(window: WindowRecord) {
  const item = { ...window, bounds: { ...window.bounds, x: 0, y: 0 } }
  return [
    { id: `${item.id}/title`, item, region: { ...item.bounds, height: TITLE_HEIGHT }, type: 'title' as const },
    { id: `${item.id}/resize`, item, region: { x: item.bounds.width - 12, y: item.bounds.height - 12, width: 12, height: 12 }, type: 'resize' as const },
  ]
}
