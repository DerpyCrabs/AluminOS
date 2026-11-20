import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readdir, readFile } from 'node:fs/promises'
import { pathToFileURL } from 'node:url'
import { Window } from 'happy-dom'
import type { Rect, ShellBridge, ShellState } from '../src/model.ts'
import type { ConnectionBridge, ConnectionSnapshot } from '../src/connection.ts'

test('compiled shell routes controls through native identities and refreshes on owner events', async () => {
  const window = new Window({ url: 'https://aluminos.test/shell' })
  const document = window.document
  window.localStorage.setItem('app-theme', JSON.stringify({ state: { palette: 'caffeine', mode: 'dark' }, version: 0 }))
  document.body.innerHTML = '<div id="root"></div>'
  for (const name of ['window', 'document', 'HTMLElement', 'Element', 'Node', 'Text', 'Comment', 'Event', 'CustomEvent', 'MutationObserver', 'DocumentFragment']) {
    Object.defineProperty(globalThis, name, { value: name === 'window' ? window : name === 'document' ? document : (window as any)[name], configurable: true })
  }
  const systemPreference = window.matchMedia('(prefers-color-scheme: dark)')
  window.matchMedia = () => systemPreference
  const calls: unknown[][] = []
  const regions: unknown[] = []
  const commits: string[] = []
  let appLaunchAccepted = false
  let focusAccepted = true
  window.HTMLElement.prototype.getBoundingClientRect = function () {
    if (this.classList.contains('panel')) return new window.DOMRect(0, 0, 1024, 40)
    if (this.classList.contains('server-panel')) return new window.DOMRect(650, 53, 360, 450)
    if (this.classList.contains('launcher')) return new window.DOMRect(14, 53, 340, 470)
    if (this.classList.contains('chrome-slice')) return new window.DOMRect(...['left', 'top', 'width', 'height'].map(key => Number.parseFloat((this.style as any)[key])) as [number, number, number, number])
    return new window.DOMRect()
  }
  const ordered = (value: readonly Rect[]) => value.map(r => `${r.x},${r.y},${r.width},${r.height}`).sort()
  const assertRegions = (extra: readonly Rect[] = []) => assert.deepEqual(ordered(regions.at(-1) as Rect[]), ordered([
    { x: 0, y: 0, width: 1024, height: 40 }, ...extra,
  ]))
  let state: ShellState = { revision: '1', layoutRevision: '1', output: { width: 1024, height: 768 }, focused: '9007199254740993', windows: [
    { id: '9007199254740993', viewId: '9007199254740995', title: 'Notes', url: '', bounds: { x: 80, y: 80, width: 400, height: 300 }, role: 'application', closing: false },
    { id: '9007199254740994', viewId: '9007199254740996', title: 'Web', url: 'https://ladybird.org', bounds: { x: 600, y: 80, width: 400, height: 300 }, role: 'browser', closing: false, canGoBack: true, canGoForward: false },
  ] }
  const bridge: ShellBridge = {
    snapshot: () => state,
    selectRefresh: (output, rate) => { calls.push(['refresh', output, rate]); return true },
    setTheme: (palette, mode) => { state = { ...state, revision: `theme-${palette}-${mode}`, theme: { palette, mode } as ShellState['theme'] }; return true },
    commitFrame: (revision, value) => { commits.push(revision); regions.push(value); return true },
    createBrowser: url => { calls.push(['createBrowser', url]); return true },
    openApplication: id => { calls.push(['openApplication', id]); return appLaunchAccepted },
    navigate: (id, url) => { calls.push(['navigate', id, url]); return true },
    back: id => { calls.push(['back', id]); return true },
    forward: id => { calls.push(['forward', id]); return true },
    reload: id => { calls.push(['reload', id]); return true },
    focus: id => { calls.push(['focus', id]); return focusAccepted },
    setBounds: (...args) => { calls.push(['setBounds', ...args]); return true },
    close: id => { calls.push(['close', id]); return true },
  }
  const settle = () => new Promise(resolve => setTimeout(resolve, 15))
  const surface = async (id: string | null) => {
    state = { ...state, revision: `surface-${id}-${state.revision}`, surfaceWindowId: id }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
  }
  try {
    const assets = new URL('../../dist/assets/', import.meta.url)
    const files = await readdir(assets)
    const bundle = files.find(name => name.endsWith('.js'))
    const stylesheet = files.find(name => name.endsWith('.css'))
    assert.ok(bundle, 'production bundle must exist')
    assert.ok(stylesheet, 'production stylesheet must exist')
    const style = document.createElement('style')
    style.textContent = await readFile(new URL(stylesheet, assets), 'utf8')
    document.head.append(style)
    await import(pathToFileURL(new URL(bundle, assets).pathname).href)
    await settle()
    assert.equal(document.getElementById('root')!.childElementCount, 0, 'loading the document does not require native methods')
    document.dispatchEvent(new window.Event('aluminos-native-ready'))
    assert.equal(commits.length, 0, 'an event without a native capability cannot start the shell')
    ;(window as any).aluminosShell = bridge
    document.dispatchEvent(new window.Event('aluminos-native-ready'))
    await settle()
    const firstCommitCount = commits.length
    document.dispatchEvent(new window.Event('aluminos-native-ready'))
    await settle()
    assert.equal(commits.length, firstCommitCount, 'duplicate readiness cannot mount another shell')
    assert.equal(document.querySelectorAll('.desktop').length, 1)
    assert.equal(document.querySelector('.titlebar'), null, 'root surface contains no window decorations')
    assertRegions()
    assert.equal(document.querySelector('.wifi-toggle'), null)
    const displays = [
      { x: 0, y: 0, width: 1024, height: 768, refreshMilliHz: 60000, refreshOptions: [60000] },
      { x: 1024, y: 0, width: 2560, height: 1600, refreshMilliHz: 119998, refreshOptions: [75000, 119998] },
    ]
    state = { ...state, revision: 'dual', outputs: displays }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    document.querySelector<HTMLElement>('.display-settings')!.click()
    await settle()
    assert.equal(document.querySelector<HTMLButtonElement>('[data-rate="119998"]')!.disabled, true)
    document.querySelector<HTMLElement>('[data-rate="75000"]')!.click()
    assert.deepEqual(calls.pop(), ['refresh', 1, 75000])
    const active = state.focused
    state = { ...state, revision: 'panel-focus', focused: null }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    document.querySelector<HTMLElement>('[data-destination="1"]')!.click()
    assert.deepEqual(calls.splice(-2), [['setBounds', active, 1104, 80, 400, 300], ['focus', active]])
    document.querySelector<HTMLElement>('.display-settings')!.click()
    state = { ...state, focused: active }
    state = { ...state, outputs: undefined }
    state = { ...state, revision: 'scan', wifi: [{ ssid: 'Lab network', bssid: '020304050607', channel: 44, personal: true }] }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    document.querySelector<HTMLElement>('.wifi-toggle')!.click()
    await settle()
    assert.match(document.querySelector('[aria-label="Wi-Fi networks"]')!.textContent, /Lab network · Channel 44/)
    document.querySelector<HTMLElement>('.wifi-toggle')!.click()
    await settle()
    assert.equal(document.querySelector('[aria-label="Wi-Fi networks"]'), null)
    const themeMutations: unknown[] = []
    const themeObserver = new window.MutationObserver(records => themeMutations.push(...records))
    themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] })
    const beforeMove = state
    const moveCommitCount = commits.length
    state = { ...state, revision: 'translated-window', windows: state.windows.map((item, index) =>
      index === 0 ? { ...item, bounds: { ...item.bounds, x: item.bounds.x + 20 } } : item) }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    assert.equal(themeMutations.length, 0, 'moving a native window must not rewrite the root theme attribute')
    assert.equal(commits.length, moveCommitCount, 'window translation preserves the root raster and its local input regions')
    state = { ...beforeMove, revision: 'changed-native-theme', theme: { palette: 'cosmic-night', mode: 'light' } }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    assert.equal(document.documentElement.getAttribute('data-theme'), 'cosmic-night-light')
    assert.equal(themeMutations.length, 1, 'a real native theme change updates the root once')
    themeObserver.disconnect()
    state = { ...beforeMove, revision: 'restored-native-theme' }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    const commitCount = commits.length
    state = { ...state, revision: 'new-layout-same-regions', layoutRevision: '2' }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    assert.ok(commits.length > commitCount, 'unchanged rectangles still commit a new native layout identity')
    assert.equal(commits.at(-1), '2')
    const initialWindows = state.windows
    state = { ...state, revision: 'raised-window', windows: [initialWindows[1], initialWindows[0]] }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    assert.deepEqual(Array.from(document.querySelectorAll('.task'), item => item.textContent), ['Notes', 'Web'], 'raising a window must not move its task button')
    assert.deepEqual(Array.from(document.querySelectorAll('.task'), item => item.getAttribute('data-window-id')), initialWindows.map(item => item.id), 'task IDs remain opaque and exact')
    assert.equal(document.querySelector('.titlebar'), null, 'raising native windows never paints their chrome into the root surface')
    state = { ...state, revision: 'task-metadata', windows: [{ ...initialWindows[1], title: 'Renamed web', closing: true }, initialWindows[0]] }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    assert.deepEqual(Array.from(document.querySelectorAll('.task'), item => item.textContent), ['Notes', 'Renamed web'])
    assert.equal((document.querySelectorAll('.task')[1] as any).disabled, true, 'stable positions still consume current native closing state')
    ;(document.querySelectorAll('.task')[0] as any).click()
    assert.deepEqual(calls.pop(), ['focus', initialWindows[0].id], 'the stable task retains its exact native identity')
    state = { ...state, revision: 'restore-window-order', windows: initialWindows }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    const addressKey = (options: Record<string, unknown> = {}) => {
      const event = new window.KeyboardEvent('keydown', { key: 'l', ctrlKey: true, bubbles: true, cancelable: true, ...options })
      window.dispatchEvent(event)
      return event
    }
    state = { ...state, revision: 'address-browser', focused: '9007199254740994' }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    await surface('9007199254740994')
    assert.equal(document.querySelector('.panel'), null, 'decoration has its own local surface')
    assert.equal(document.querySelectorAll('.titlebar').length, 1)
    const focusedAddress = document.querySelector('[data-window-id="9007199254740994"]') as any
    const beforeShortcut = calls.length
    assert.equal(addressKey().defaultPrevented, true)
    assert.equal(document.activeElement, focusedAddress)
    assert.equal(focusedAddress.selectionStart, 0)
    assert.equal(focusedAddress.selectionEnd, focusedAddress.value.length)
    assert.equal(calls.length, beforeShortcut, 'address focus must not invoke native window focus or navigation')
    focusedAddress.blur()
    for (const options of [{ ctrlKey: false }, { altKey: true }, { metaKey: true }]) {
      assert.equal(addressKey(options).defaultPrevented, false)
      assert.notEqual(document.activeElement, focusedAddress)
    }
    await surface(null)
    state = { ...state, revision: 'address-app', focused: '9007199254740993' }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    assert.equal(addressKey().defaultPrevented, true)
    await settle()
    const launcherAddress = document.getElementById('address') as any
    assert.ok(launcherAddress, 'an app-focused address shortcut opens the launcher')
    assert.equal(document.activeElement, launcherAddress)
    assert.equal(launcherAddress.selectionStart, 0)
    assert.equal(launcherAddress.selectionEnd, launcherAddress.value.length)
    launcherAddress.setSelectionRange(3, 3)
    addressKey()
    assert.equal(launcherAddress.selectionStart, 0)
    assert.equal(launcherAddress.selectionEnd, launcherAddress.value.length)
    assert.equal(calls.length, beforeShortcut, 'launcher address focus must not steal focus through the native bridge')
    ;(document.querySelector('.launcher-toggle') as any).click()
    await settle()
    assertRegions()
    await surface('9007199254740994')
    const address = document.querySelector('.browser-address input') as any
    address.value = 'https://example.com/next'
    address.dispatchEvent(new window.Event('input', { bubbles: true }))
    await settle()
    document.querySelector('.browser-address')!.dispatchEvent(new window.Event('submit', { bubbles: true, cancelable: true }))
    await settle()
    assert.deepEqual(calls.pop(), ['navigate', '9007199254740994', 'https://example.com/next'])
    ;(document.querySelector('.history') as any).click()
    assert.deepEqual(calls.pop(), ['back', '9007199254740994'])
    assert.equal((document.querySelectorAll('.history')[1] as any).disabled, true)
    ;(document.querySelector('.reload') as any).click()
    assert.deepEqual(calls.pop(), ['reload', '9007199254740994'])
    await surface(null)
    ;(document.querySelector('.task') as any).click()
    assert.deepEqual(calls.pop(), ['focus', '9007199254740993'])
    ;(document.querySelector('.launcher-toggle') as any).click()
    await settle()
    assertRegions([{ x: 14, y: 53, width: 340, height: 470 }])
    ;(document.querySelector('.app-tile') as any).click()
    await settle()
    assert.deepEqual(calls.pop(), ['createBrowser', 'https://ladybird.org'])
    assertRegions()
    ;(document.querySelector('.launcher-toggle') as any).click()
    await settle()
    const derp = () => document.querySelector('[data-application="derp"]') as any
    assert.ok(derp(), 'the launcher exposes the native Derp application')
    derp().click()
    await settle()
    assert.deepEqual(calls.pop(), ['openApplication', 'derp'])
    assert.ok(document.querySelector('.launcher'), 'a rejected launch keeps the launcher available')
    assert.match(document.querySelector('[role="alert"]')?.textContent ?? '', /application could not be opened/)
    assert.equal(document.querySelectorAll('.task').length, 2, 'rejection cannot invent a window')
    appLaunchAccepted = true
    derp().click()
    await settle()
    assert.deepEqual(calls.pop(), ['openApplication', 'derp'])
    assert.equal(document.querySelector('.launcher'), null)
    assert.equal(document.querySelector('[role="alert"]'), null, 'accepted retry clears its previous error')
    assert.equal(document.querySelectorAll('.task').length, 2, 'admission waits for the native window snapshot')
    assertRegions()
    ;(document.querySelector('.launcher-toggle') as any).click()
    await settle()
    ;(document.querySelector('[data-application="vkquake"]') as any).click()
    await settle()
    assert.deepEqual(calls.pop(), ['openApplication', 'vkquake'])
    assert.equal(document.querySelector('.launcher'), null)
    await surface('9007199254740993')
    ;(document.querySelector('.close') as any).click()
    assert.deepEqual(calls.pop(), ['close', '9007199254740993'])
    // Only the native state event removes the window; the frontend never
    // invents successful close or creates a replacement browser texture.
    assert.ok(document.querySelector('.window-title'))
    calls.length = 0
    ;(document.querySelector('.titlebar') as any).dispatchEvent(new window.PointerEvent('pointerdown', { bubbles: true, button: 0, pointerId: 7, clientX: 20, clientY: 10 }))
    window.dispatchEvent(new window.PointerEvent('pointermove', { pointerId: 7, clientX: 110, clientY: 110 }))
    assert.deepEqual(calls, [], 'window movement belongs exclusively to the compositor')
    state = { ...state, revision: 'layout-start', output: { width: 1024, height: 768 }, windows: initialWindows }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    calls.length = 0
    ;(document.querySelector('.maximize') as any).click()
    assert.deepEqual(calls.pop(), ['setBounds', initialWindows[0].id, 0, 40, 1024, 728], 'maximize changes the real native viewport')
    state = { ...state, revision: 'maximized', windows: [{ ...initialWindows[0], bounds: { x: 0, y: 40, width: 1024, height: 728 } }, initialWindows[1]] }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    ;(document.querySelector('.maximize') as any).click()
    assert.deepEqual(calls.pop(), ['setBounds', initialWindows[0].id, 80, 80, 400, 300])
    state = { ...state, revision: 'restored', windows: initialWindows }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    calls.length = 0
    ;(document.querySelector('.titlebar') as any).dispatchEvent(new window.MouseEvent('dblclick', { bubbles: true }))
    assert.deepEqual(calls.pop(), ['setBounds', initialWindows[0].id, 0, 40, 1024, 728], 'a title double-click uses native maximize admission')
    calls.length = 0
    await surface('9007199254740994')
    ;(document.querySelector('.browser-address input') as any).dispatchEvent(new window.MouseEvent('dblclick', { bubbles: true }))
    await surface('9007199254740993')
    assert.equal(calls.length, 0, 'word selection in browser controls must not maximize a window')
    focusAccepted = false
    ;(document.querySelector('.maximize') as any).click()
    assert.deepEqual(calls, [['focus', initialWindows[0].id]], 'maximize cannot move a window after native focus rejection')
    focusAccepted = true
    calls.length = 0
    await surface(null)
    ;(document.querySelector('.workspace-actions button') as any).click()
    assert.deepEqual(calls.filter(call => call[0] === 'setBounds'), [
      ['setBounds', initialWindows[0].id, 0, 40, 512, 728], ['setBounds', initialWindows[1].id, 512, 40, 512, 728],
    ])
    await settle()
    calls.length = 0
    ;(document.querySelectorAll('.workspace-actions button')[1] as any).click()
    assert.deepEqual(calls.filter(call => call[0] === 'setBounds'), [
      ['setBounds', initialWindows[0].id, 80, 80, 400, 300], ['setBounds', initialWindows[1].id, 600, 80, 400, 300],
    ])
    const singleMonitorState = state
    state = { ...state, revision: 'two-monitors', output: { width: 4480, height: 1600 },
      outputs: [{ x: 0, y: 0, width: 1920, height: 1280 }, { x: 1920, y: 0, width: 2560, height: 1600 }],
      windows: [{ ...initialWindows[0], bounds: { x: 2100, y: 80, width: 800, height: 600 } }, initialWindows[1]] }
    await surface(initialWindows[0].id)
    calls.length = 0
    ;(document.querySelector('.maximize') as any).click()
    assert.deepEqual(calls.pop(), ['setBounds', initialWindows[0].id, 1920, 40, 2560, 1560], 'compiled chrome maximizes on its physical monitor')
    state = { ...singleMonitorState, revision: 'single-monitor-again' }
    await surface(null)
    calls.length = 0
    ;(document.querySelector('.launcher-toggle') as any).click()
    await settle()
    const themeAddress = document.getElementById('address')
    const palette = document.querySelector('[data-palette="caffeine"]') as any
    assert.ok(palette, 'appearance controls are available in the live launcher')
    palette.click()
    await settle()
    assert.equal(document.documentElement.getAttribute('data-theme'), 'caffeine-dark')
    const mode = document.querySelector('[data-mode="light"]') as any
    mode.click()
    await settle()
    assert.equal(document.documentElement.getAttribute('data-theme'), 'caffeine-light')
    assert.equal(document.getElementById('address'), themeAddress, 'theme changes preserve the native editor DOM identity')
    assert.deepEqual(JSON.parse(window.localStorage.getItem('app-theme')!), { state: { palette: 'caffeine', mode: 'light' }, version: 0 })
    assert.match(window.getComputedStyle(document.querySelector('.panel')!).backgroundColor, /^(?:#fafaf9|rgb\(250, 250, 249\))$/)
    assert.match(window.getComputedStyle(document.querySelector('.address-row input')!).color, /^(?:#1a1816|rgb\(26, 24, 22\))$/)
    assert.match(window.getComputedStyle(document.querySelector('.wallpaper')!).backgroundColor, /^(?:#f5f4f2|rgb\(245, 244, 242\))$/)
    assert.match(window.getComputedStyle(document.querySelector('.desktop')!).backgroundColor, /^(?:initial|transparent|rgba\(0, 0, 0, 0\))$/, 'theme cannot occlude retained native bodies')
    ;(document.querySelector('[data-mode="system"]') as any).click()
    await settle()
    Object.defineProperty(systemPreference, 'matches', { value: true, configurable: true })
    systemPreference.dispatchEvent(new window.Event('change'))
    assert.equal(document.documentElement.getAttribute('data-theme'), 'caffeine-dark', 'system mode follows the live media preference')
    Object.defineProperty(systemPreference, 'matches', { value: false, configurable: true })
    systemPreference.dispatchEvent(new window.Event('change'))
    assert.equal(document.documentElement.getAttribute('data-theme'), 'caffeine-light')
    ;(document.querySelector('[data-mode="dark"]') as any).click()
    await settle()
    systemPreference.dispatchEvent(new window.Event('change'))
    assert.equal(document.documentElement.getAttribute('data-theme'), 'caffeine-dark', 'an explicit mode ignores system changes')
    const escape = new window.KeyboardEvent('keydown', { key: 'Escape', cancelable: true })
    window.dispatchEvent(escape)
    await settle()
    assert.equal(escape.defaultPrevented, true)
    assert.equal(document.querySelector('.launcher'), null, 'Escape dismisses the launcher and releases its mask')
    await surface('9007199254740993')
    assert.equal(document.documentElement.getAttribute('data-theme'), 'caffeine-dark', 'decoration clients consume the shared appearance')
    await surface(null)
    let connection: ConnectionSnapshot = { generation: '9007199254740999', state: 'connected', selected: { kind: 'external', origin: 'https://old.example.com' }, pending: null, switching: false, error: null }
    let rejectConnection = false
    let rejectInOs = false
    let rejectSnapshot = true
    const connections: unknown[][] = []
    const connectionBridge: ConnectionBridge = {
      getConnection: () => { if (rejectSnapshot) throw new TypeError('Stale'); return connection },
      connectExternal: origin => { connections.push(['connectExternal', origin]); if (rejectConnection) throw new TypeError('UnsupportedTransport'); return connection = { ...connection, switching: true, pending: { kind: 'external', origin } } },
      disconnect: () => { connections.push(['disconnect']); return connection = { ...connection, switching: true, pending: null } },
      retry: () => { connections.push(['retry']); return connection = { ...connection, state: 'connecting', error: null } },
      selectInOs: () => { connections.push(['selectInOs']); if (connection.inOsAvailable !== true) throw new TypeError('InOsUnavailable'); if (rejectInOs) throw new TypeError('CloseVeto'); return connection = { ...connection, switching: true, pending: { kind: 'in-os' } } },
    }
    ;(window as any).derpConnection = connectionBridge
    state = { ...state, revision: 'connection-start' }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    ;(document.querySelector('.server-toggle') as any).click()
    await settle()
    assert.equal(document.querySelector('.launcher'), null)
    assert.equal(document.querySelectorAll('.task').length, 2, 'a failed optional server snapshot cannot stop desktop refresh')
    assert.match(document.querySelector('.server-panel')?.textContent ?? '', /Server controls are not available/)
    assert.match(document.querySelector('.server-error')?.textContent ?? '', /server changed/)
    assert.equal((document.querySelector('.connect-server') as any).disabled, true)
    ;(document.querySelector('.launcher-toggle') as any).click()
    await settle()
    const unknownLaunch = document.querySelector('[data-application="derp"]') as any
    assert.equal(unknownLaunch.disabled, true, 'an installed bridge with unknown state disables launch')
    const launchCount = calls.filter(call => call[0] === 'openApplication').length
    unknownLaunch.dispatchEvent(new window.MouseEvent('click', { bubbles: true, cancelable: true }))
    await settle()
    assert.equal(calls.filter(call => call[0] === 'openApplication').length, launchCount, 'the launch handler also rejects an unknown native state')
    ;(document.querySelector('.server-toggle') as any).click()
    await settle()
    rejectSnapshot = false
    ;(document.querySelector('.refresh-server') as any).click()
    await settle()
    assert.equal(document.querySelector('.refresh-server'), null, 'read recovery needs no timer or fabricated desktop revision')
    ;(document.querySelector('.launcher-toggle') as any).click()
    await settle()
    assert.equal((document.querySelector('[data-application="derp"]') as any).disabled, false, 'native recovery restores launch admission')
    ;(document.querySelector('.server-toggle') as any).click()
    await settle()

    assert.equal(document.querySelector('.connection-status')?.textContent, 'Connected')
    assert.ok(document.querySelector('.connection-dot[data-state="connected"]'))
    assert.match(window.getComputedStyle(document.querySelector('.connection-dot')!).backgroundColor, /^(?:#2f9e44|rgb\(47, 158, 68\))$/)
    const origin = document.getElementById('server-origin') as any
    assert.equal(origin.value, 'https://old.example.com')
    assert.equal((document.querySelector('.in-os-server') as any).disabled, true, 'no frontend-only in-OS success is offered')
    const nativeExternal = connection
    const inOsCalls = () => connections.filter(call => call[0] === 'selectInOs').length
    const forceInOs = () => document.querySelector('.in-os-server')!.dispatchEvent(new window.MouseEvent('click', { bubbles: true, cancelable: true }))
    const changedConnection = async (revision: string) => { state = { ...state, revision }; window.dispatchEvent(new window.Event('aluminos-shell-state')); await settle() }
    forceInOs(); await settle()
    assert.equal(inOsCalls(), 0, 'missing capability cannot be bypassed by a forced click')
    connection = { ...connection, inOsAvailable: false }
    await changedConnection('in-os-unavailable')
    forceInOs(); await settle()
    assert.equal(inOsCalls(), 0, 'explicit native false cannot admit a selection')
    connection = { ...connection, inOsAvailable: true }
    await changedConnection('in-os-installed')
    assert.equal((document.querySelector('.in-os-server') as any).disabled, false, 'only actual native true enables in-OS selection')
    assert.equal(document.querySelector('.in-os-server')?.textContent, 'In AluminOS')
    connection = { ...connection, inOsAvailable: false }
    forceInOs(); await settle()
    assert.equal(inOsCalls(), 0, 'handler rereads capability before admitting a stale enabled button')
    assert.equal((document.querySelector('.in-os-server') as any).disabled, true)
    connection = { ...connection, inOsAvailable: true, switching: true, pending: { kind: 'in-os' } }
    await changedConnection('in-os-switching')
    assert.equal((document.querySelector('.in-os-server') as any).disabled, true)
    forceInOs(); await settle()
    assert.equal(inOsCalls(), 0, 'a native switch blocks in-OS admission')
    connection = { ...connection, switching: false, pending: null }
    await changedConnection('in-os-idle')
    rejectSnapshot = true
    forceInOs(); await settle()
    assert.equal(inOsCalls(), 0, 'unknown fresh snapshot rejects the action')
    assert.equal((document.querySelector('.in-os-server') as any).disabled, true)
    assert.equal(document.querySelectorAll('.task').length, 2, 'optional capability failure preserves the desktop')
    rejectSnapshot = false
    await changedConnection('in-os-recovered')
    rejectInOs = true
    ;(document.querySelector('.in-os-server') as any).click()
    await settle()
    assert.equal(inOsCalls(), 1)
    assert.match(document.querySelector('.server-error')?.textContent ?? '', /application prevented/)
    assert.equal(document.querySelector('.server-selection')?.textContent, 'https://old.example.com', 'close veto preserves the native server selection')
    assert.equal(document.querySelector('[data-connection-generation]')?.getAttribute('data-connection-generation'), '9007199254740999')
    rejectInOs = false
    ;(document.querySelector('.in-os-server') as any).click()
    await settle()
    assert.equal(inOsCalls(), 2)
    assert.equal(document.querySelector('.connection-status')?.textContent, 'Switching to In AluminOS…')
    assert.equal(document.querySelector('.server-selection')?.textContent, 'https://old.example.com', 'admission preserves the old native selection')
    assert.equal(document.querySelector('[data-connection-generation]')?.getAttribute('data-connection-generation'), '9007199254740999')
    connection = { ...connection, generation: '9007199254741000', state: 'connecting', selected: { kind: 'in-os' }, switching: false, pending: null }
    await changedConnection('in-os-committed')
    assert.equal(document.querySelector('.server-selection')?.textContent, 'In AluminOS')
    assert.equal(document.querySelector('.connection-status')?.textContent, 'Connecting…', 'native availability and admission never fabricate Connected')
    assert.equal(document.querySelector('.connection-dot[data-state="connected"]'), null)
    connection = nativeExternal
    await changedConnection('external-fixture-restored')
    const typeOrigin = (value: string) => { origin.value = value; origin.dispatchEvent(new window.Event('input', { bubbles: true })) }
    typeOrigin('http://192.0.2.1')
    rejectConnection = true
    document.querySelector('.server-panel form')!.dispatchEvent(new window.Event('submit', { bubbles: true, cancelable: true }))
    await settle()
    assert.deepEqual(connections.pop(), ['connectExternal', 'http://192.0.2.1'])
    assert.match(document.querySelector('.server-error')?.textContent ?? '', /HTTPS.*DNS/)
    assert.equal(document.querySelector('.server-selection')?.textContent, 'https://old.example.com')
    assert.equal(origin.value, 'http://192.0.2.1', 'native rejection preserves the entered draft')
    typeOrigin('https://next.example.com')
    rejectConnection = false
    document.querySelector('.server-panel form')!.dispatchEvent(new window.Event('submit', { bubbles: true, cancelable: true }))
    await settle()
    assert.deepEqual(connections.pop(), ['connectExternal', 'https://next.example.com'])
    assert.equal(document.querySelector('.connection-status')?.textContent, 'Switching to https://next.example.com…')
    assert.equal(document.querySelector('.server-selection')?.textContent, 'https://old.example.com', 'admission does not optimistically replace the selection')
    assert.equal(document.querySelector('[data-connection-generation]')?.getAttribute('data-connection-generation'), '9007199254740999')
    assert.equal((document.querySelector('.connect-server') as any).disabled, true)
    assert.equal(origin.disabled, true)
    ;(document.querySelector('.launcher-toggle') as any).click()
    await settle()
    assert.equal(document.querySelector('.server-panel'), null)
    assert.equal((document.querySelector('[data-application="derp"]') as any).disabled, true, 'switch/drain prevents app launch')
    ;(document.querySelector('.server-toggle') as any).click()
    await settle()
    connection = { ...connection, generation: '9007199254741000', state: 'failed', selected: connection.pending, pending: null, switching: false, error: 'Transport' }
    state = { ...state, revision: 'connection-feed-failure' }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    assert.equal(document.querySelector('.connection-status')?.textContent, 'Connection failed')
    assert.ok(document.querySelector('.connection-dot[data-state="failed"]'))
    assert.match(window.getComputedStyle(document.querySelector('.connection-dot')!).backgroundColor, /^(?:#d9485f|rgb\(217, 72, 95\))$/)
    assert.equal(document.querySelector('.server-selection')?.textContent, 'https://next.example.com')
    assert.equal(document.querySelector('[data-connection-generation]')?.getAttribute('data-connection-generation'), '9007199254741000')
    ;(document.querySelector('.server-actions button') as any).click()
    await settle()
    assert.deepEqual(connections.pop(), ['retry'])
    assert.equal(document.querySelector('.connection-status')?.textContent, 'Connecting…')
    ;(document.querySelectorAll('.server-actions button')[1] as any).click()
    await settle()
    assert.deepEqual(connections.pop(), ['disconnect'])
    assert.equal(document.querySelector('.connection-status')?.textContent, 'Disconnecting…')
    assert.ok(document.querySelector('.connection-dot[data-state="switching"]'))
    connection = { ...connection, state: 'disconnected', switching: false }
    state = { ...state, revision: 'connection-disconnected' }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    assert.equal(document.querySelector('.connection-status')?.textContent, 'Disconnected')
    window.dispatchEvent(new window.KeyboardEvent('keydown', { key: 'Escape', cancelable: true }))
    await settle()
    assert.equal(document.querySelector('.server-panel'), null)
    assert.equal(inOsCalls(), 2, 'only the native-capable idle attempts reached selectInOs')
    state = { ...state, revision: '4', output: { width: 800, height: 600 }, focused: null, windows: [] }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    assert.equal(document.querySelector('.window-title'), null)
    assert.equal(document.querySelectorAll('.task').length, 0)
    assert.deepEqual(regions.at(-1), [{ x: 0, y: 0, width: 800, height: 40, target: 0 }], 'removed chrome releases its native input and mask regions')
  } finally {
    window.dispatchEvent(new window.Event('blur'))
    await window.happyDOM.close()
  }
})
