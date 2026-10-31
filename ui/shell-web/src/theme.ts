// Compatible with Derp's app-theme persisted envelope and legacy preference keys.
export type ThemePalette = 'default' | 'caffeine' | 'cosmic-night'
export type ThemeMode = 'light' | 'dark' | 'system'
export interface Theme { readonly palette: ThemePalette; readonly mode: ThemeMode }
export const DEFAULT_THEME: Theme = { palette: 'default', mode: 'dark' }
export function parseTheme(value: unknown): Theme | undefined {
  if (!value || typeof value !== 'object') return
  const { palette, mode } = value as Record<string, unknown>
  if ((palette === 'default' || palette === 'caffeine' || palette === 'cosmic-night') && (mode === 'light' || mode === 'dark' || mode === 'system')) return { palette, mode }
}
export function readTheme(storage: Pick<Storage, 'getItem'>): Theme {
  try {
    const saved = storage.getItem('app-theme')
    if (saved) { const parsed = parseTheme(JSON.parse(saved)?.state); if (parsed) return parsed }
  } catch { /* A broken envelope can still have usable legacy preferences. */ }
  try {
    const palette = storage.getItem('theme-palette'), mode = storage.getItem('theme-mode')
    return { palette: palette === 'caffeine' || palette === 'cosmic-night' ? palette : 'default',
      mode: mode === 'light' || mode === 'system' ? mode : 'dark' }
  } catch { return DEFAULT_THEME }
}
export function writeTheme(storage: Pick<Storage, 'setItem'>, theme: Theme): void {
  try { storage.setItem('app-theme', JSON.stringify({ state: theme, version: 0 })) } catch { /* An unavailable store does not prevent session theme changes. */ }
}
export function resolveTheme(theme: Theme, systemDark: boolean): string {
  return `${theme.palette}-${theme.mode === 'system' ? systemDark ? 'dark' : 'light' : theme.mode}`
}
