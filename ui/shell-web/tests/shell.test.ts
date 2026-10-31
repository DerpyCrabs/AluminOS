import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readdir, readFile } from 'node:fs/promises'
import { pathToFileURL } from 'node:url'
import { Window } from 'happy-dom'
import type { Rect, ShellBridge, ShellState } from '../src/model.ts'

test('compiled shell routes controls through native identities and refreshes on owner events', async () => {
  const window = new Window({ url: 'https://aluminos.test/shell' })
  const document = window.document
  document.body.innerHTML = '<div id="root"></div>'
  for (const name of ['window', 'document', 'HTMLElement', 'Element', 'Node', 'Text', 'Comment', 'Event', 'CustomEvent', 'MutationObserver', 'DocumentFragment']) {
    Object.defineProperty(globalThis, name, { value: name === 'window' ? window : name === 'document' ? document : (window as any)[name], configurable: true })
  }
  const calls: unknown[][] = []
  const regions: unknown[] = []
  let appLaunchAccepted = false
  let focusAccepted = true
  let nextFocusState: ShellState | undefined
  window.HTMLElement.prototype.getBoundingClientRect = function () {
    if (this.classList.contains('panel')) return new window.DOMRect(0, 0, 1024, 40)
    if (this.classList.contains('launcher')) return new window.DOMRect(14, 53, 340, 470)
    if (this.classList.contains('chrome-slice')) return new window.DOMRect(...['left', 'top', 'width', 'height'].map(key => Number.parseFloat((this.style as any)[key])) as [number, number, number, number])
    return new window.DOMRect()
  }
  const ordered = (value: readonly Rect[]) => value.map(r => `${r.x},${r.y},${r.width},${r.height}`).sort()
  const chromeRegions = [
    { x: 80, y: 80, width: 400, height: 36 }, { x: 468, y: 368, width: 12, height: 12 },
    { x: 600, y: 80, width: 400, height: 36 }, { x: 988, y: 368, width: 12, height: 12 },
  ]
  const assertRegions = (extra: readonly Rect[] = []) => assert.deepEqual(ordered(regions.at(-1) as Rect[]), ordered([
    ...chromeRegions, { x: 0, y: 0, width: 1024, height: 40 }, ...extra,
  ]))
  let state: ShellState = { revision: '1', output: { width: 1024, height: 768 }, focused: '9007199254740993', windows: [
    { id: '9007199254740993', viewId: '9007199254740995', title: 'Notes', url: '', bounds: { x: 80, y: 80, width: 400, height: 300 }, role: 'application', closing: false },
    { id: '9007199254740994', viewId: '9007199254740996', title: 'Web', url: 'https://ladybird.org', bounds: { x: 600, y: 80, width: 400, height: 300 }, role: 'browser', closing: false, canGoBack: true, canGoForward: false },
  ] }
  const bridge: ShellBridge = {
    snapshot: () => state,
    setInteractiveRegions: value => { regions.push(value); return true },
    createBrowser: url => { calls.push(['createBrowser', url]); return true },
    openApplication: id => { calls.push(['openApplication', id]); return appLaunchAccepted },
    navigate: (id, url) => { calls.push(['navigate', id, url]); return true },
    back: id => { calls.push(['back', id]); return true },
    forward: id => { calls.push(['forward', id]); return true },
    reload: id => { calls.push(['reload', id]); return true },
    focus: id => { calls.push(['focus', id]); if (nextFocusState) { state = nextFocusState; nextFocusState = undefined }; return focusAccepted },
    setBounds: (...args) => { calls.push(['setBounds', ...args]); return true },
    close: id => { calls.push(['close', id]); return true },
  }
  ;(window as any).aluminosShell = bridge
  const settle = () => new Promise(resolve => setTimeout(resolve, 15))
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
    assert.equal(document.querySelector('.window-title')?.textContent, 'Notes')
    assert.match(window.getComputedStyle(document.querySelector('.resize-handle')!).backgroundColor, /^(?:#253b56|rgb\(37, 59, 86\))$/, 'promoted resize bounds paint an opaque surface above browser content')
    for (const selector of ['.window-mark svg', '.chevron svg', '.reload svg', '.close svg']) {
      assert.equal(document.querySelector(selector)?.namespaceURI, 'http://www.w3.org/2000/svg', selector)
    }
    assertRegions()
    const initialWindows = state.windows
    state = { ...state, revision: 'raised-window', windows: [initialWindows[1], initialWindows[0]] }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    assert.deepEqual(Array.from(document.querySelectorAll('.task'), item => item.textContent), ['Notes', 'Web'], 'raising a window must not move its task button')
    assert.deepEqual(Array.from(document.querySelectorAll('.task'), item => item.getAttribute('data-window-id')), initialWindows.map(item => item.id), 'task IDs remain opaque and exact')
    assert.ok(document.querySelector('.titlebar .browser-address'), 'chrome keeps native bottom-to-top stacking order')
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
    ;(document.querySelector('.close') as any).click()
    assert.deepEqual(calls.pop(), ['close', '9007199254740993'])
    // Only the native state event removes the window; the frontend never
    // invents successful close or creates a replacement browser texture.
    assert.ok(document.querySelector('.window-title'))
    calls.length = 0
    focusAccepted = false
    ;(document.querySelector('.titlebar') as any).dispatchEvent(new window.PointerEvent('pointerdown', { bubbles: true, button: 0, pointerId: 7, clientX: 100, clientY: 90 }))
    window.dispatchEvent(new window.PointerEvent('pointermove', { pointerId: 7, clientX: 110, clientY: 110 }))
    assert.deepEqual(calls, [['focus', '9007199254740993']], 'rejected focus cannot begin a drag')
    focusAccepted = true
    nextFocusState = { ...state, revision: '2', windows: state.windows.map((item, index) => index ? item : { ...item, bounds: { ...item.bounds, x: 96, y: 100 } }) }
    ;(document.querySelector('.titlebar') as any).dispatchEvent(new window.PointerEvent('pointerdown', { bubbles: true, button: 0, pointerId: 7, clientX: 100, clientY: 90 }))
    window.dispatchEvent(new window.PointerEvent('pointermove', { pointerId: 7, clientX: 110, clientY: 110 }))
    assert.deepEqual(calls.pop(), ['setBounds', '9007199254740993', 106, 120, 400, 300], 'drag starts from geometry refreshed after native focus')
    state = { ...state, revision: '3', output: { width: 800, height: 600 } }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    calls.length = 0
    window.dispatchEvent(new window.PointerEvent('pointermove', { pointerId: 7, clientX: 200, clientY: 180 }))
    assert.equal(calls.some(call => call[0] === 'setBounds'), false, 'output reflow cancels the old gesture')
    state = { ...state, revision: '4', focused: null, windows: [] }
    window.dispatchEvent(new window.Event('aluminos-shell-state'))
    await settle()
    assert.equal(document.querySelector('.window-title'), null)
    assert.equal(document.querySelectorAll('.task').length, 0)
    assert.deepEqual(regions.at(-1), [{ x: 0, y: 0, width: 800, height: 40 }], 'removed chrome releases its native input and mask regions')
  } finally {
    window.dispatchEvent(new window.Event('blur'))
    await window.happyDOM.close()
  }
})
