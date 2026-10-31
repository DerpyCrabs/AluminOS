import { test } from 'node:test'
import assert from 'node:assert/strict'
import { DEFAULT_THEME, parseTheme, readTheme, resolveTheme, writeTheme } from '../src/theme.ts'
test('accepts Derp persisted envelope and legacy keys; rejects malformed preferences', () => {
  const store = new Map<string, string>(), storage = { getItem: (key: string) => store.get(key) ?? null, setItem: (key: string, value: string) => { store.set(key, value) } }
  assert.deepEqual(readTheme(storage), DEFAULT_THEME)
  storage.setItem('theme-palette', 'caffeine'); storage.setItem('theme-mode', 'light')
  assert.deepEqual(readTheme(storage), { palette: 'caffeine', mode: 'light' })
  writeTheme(storage, { palette: 'cosmic-night', mode: 'system' })
  assert.deepEqual(JSON.parse(store.get('app-theme')!), { state: { palette: 'cosmic-night', mode: 'system' }, version: 0 })
  assert.deepEqual(readTheme(storage), { palette: 'cosmic-night', mode: 'system' })
  for (const value of [null, 'dark', {}, { palette: 'evil', mode: 'dark' }, { palette: 'default', mode: 'unknown' }]) assert.equal(parseTheme(value), undefined)
  storage.setItem('app-theme', '{')
  assert.deepEqual(readTheme(storage), { palette: 'caffeine', mode: 'light' })
  storage.setItem('theme-mode', 'broken')
  assert.deepEqual(readTheme(storage), { palette: 'caffeine', mode: 'dark' })
  storage.setItem('theme-palette', 'broken')
  assert.deepEqual(readTheme(storage), DEFAULT_THEME)
  assert.deepEqual(readTheme({ getItem: () => { throw Error('Storage denied') } }), DEFAULT_THEME)
  assert.doesNotThrow(() => writeTheme({ setItem: () => { throw Error('Storage denied') } }, DEFAULT_THEME))
})
test('all three palettes resolve explicit modes and live system preference', () => {
  for (const palette of ['default', 'caffeine', 'cosmic-night'] as const) {
    assert.equal(resolveTheme({ palette, mode: 'dark' }, false), `${palette}-dark`)
    assert.equal(resolveTheme({ palette, mode: 'light' }, true), `${palette}-light`)
    assert.equal(resolveTheme({ palette, mode: 'system' }, true), `${palette}-dark`)
    assert.equal(resolveTheme({ palette, mode: 'system' }, false), `${palette}-light`)
  }
})

test('neutral tokens equal the original reference palette standard sRGB fallbacks', async () => {
  const { readFile } = await import('node:fs/promises')
  const { transform } = await import('lightningcss')
  const original = await readFile(new URL('./fixtures/default-palettes.css', import.meta.url))
  const fallback = transform({ filename: 'default-palettes.css', code: original, minify: true, targets: { chrome: 80 << 16 } }).code.toString()
  const current = await readFile(new URL('../src/themes.css', import.meta.url), 'utf8')
  const canonical = (value: string) => {
    const raw = value.trim().toLowerCase()
    if (/^#[0-9a-f]{3,4}$/.test(raw)) return '#' + [...raw.slice(1)].map(c => c+c).join('')
    return raw
  }
  const tokens = (css: string, theme: string) => {
    const block = css.match(new RegExp(`\\[data-theme=['"]?${theme}['"]?\\]\\s*\\{([^}]+)\\}`))
    assert.ok(block, theme)
    return Object.fromEntries([...block[1].matchAll(/--([\w-]+)\s*:\s*([^;]+);?/g)].map(([, key, value]) => [key, canonical(value)]))
  }
  for (const mode of ['light', 'dark']) {
    const actual = tokens(current, `default-${mode}`), expected = tokens(fallback, `default-${mode}`)
    assert.equal(Object.keys(expected).length, 13)
    assert.deepEqual(actual, expected, 'all neutral values derive from the pinned CSS converter, including alpha')
    assert.ok(Object.values(actual).every(value => /^#[0-9a-f]{6}(?:[0-9a-f]{2})?$/.test(value)), 'the OS neutral palette uses the qualified sRGB path')
  }
})
