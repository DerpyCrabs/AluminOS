import { mountMenu, openMenu } from './menu'
import { Effect } from 'effect'
import { domMount, list, makeMount, modelOwner, view } from 'effectweb'
import { taskWindows, decorationChrome, type Rect, type ShellBridge, type ShellState, type WindowRecord } from './model'
import './style.css'
import './themes.css'
import { WorkspaceLayout, moveToOutput, outputFor } from './workspace'
import { DEFAULT_THEME, readTheme, writeTheme, resolveTheme, type Theme } from './theme'
import { Icon } from './Icon'
import { canLaunchApplication, canSelectInOs, connectionError, connectionStatus, serverName, type ConnectionBridge, type ConnectionSnapshot } from './connection'

declare global { interface Window { aluminosShell?: ShellBridge; derpConnection?: ConnectionBridge } }
interface Model { readonly displaysOpen: boolean; readonly activeWindow: string | null; readonly state: ShellState | null; readonly tasks: readonly WindowRecord[]; readonly error: string; readonly launcher: boolean; readonly address: string; readonly drafts: Readonly<Record<string, string>>; readonly theme: Theme; readonly canRestore: boolean; readonly connection: ConnectionSnapshot | null; readonly wifiOpen: boolean; readonly wifiIndex: number | null; readonly wifiMessage: string; readonly serverOpen: boolean; readonly serverOrigin: string; readonly serverDirty: boolean; readonly serverError: string; readonly connectionReadError: string }
const owner = modelOwner<Model>({ displaysOpen: false, activeWindow: null, state: null, tasks: [], error: '', launcher: false, address: 'https://ladybird.org', drafts: {}, theme: DEFAULT_THEME, canRestore: false, connection: null, wifiOpen: false, wifiIndex: null, wifiMessage: '', serverOpen: false, serverOrigin: '', serverDirty: false, serverError: '', connectionReadError: '' })
const layout = new WorkspaceLayout()
const bridge = () => {
  if (!window.aluminosShell) throw new Error('Waiting for the desktop connection')
  return window.aluminosShell
}
function perform(action: () => void, failure = (error: string) => { if (owner.read().error !== error) owner.patch({ error }) }) {
  return Effect.runSync(Effect.try({ try: action, catch: (error) => String(error) }).pipe(
    Effect.map(() => true),
    Effect.catch(error => Effect.sync(() => { failure(error); return false })),
  ))
}
function refresh() {
  return perform(() => {
    const state = bridge().snapshot()
    const current = owner.read()
    if (current.state?.revision === state.revision) return
    if (state.theme) applyTheme(state.theme)
    const connectionState = readConnection()
    const connection = connectionState.connection
    layout.reconcile(state)
    const live = new Set(state.windows.map(w => w.id))
    const entries = Object.entries(current.drafts).filter(([id]) => live.has(id))
    const drafts = entries.length === Object.keys(current.drafts).length ? current.drafts : Object.fromEntries(entries)
    owner.patch({ state, activeWindow: state.focused ?? (current.activeWindow && live.has(current.activeWindow) ? current.activeWindow : null), ...(state.theme ? { theme: state.theme } : {}), tasks: taskWindows(current.tasks, state.windows), error: '', drafts, canRestore: layout.hasFloating(), ...connectionState, ...(!current.serverDirty ? { serverOrigin: connection?.selected?.kind === 'external' ? connection.selected.origin : current.serverOrigin } : {}) })
  })
}
function accepted(ok: boolean, message = 'The window could not complete that action') { if (!ok) throw new Error(message) }
const promotedElements = new Set<HTMLElement>()
let regionSignature = ''
let focusLauncherAddress = false
let systemPreference: MediaQueryList | undefined
const launcherAddressMount = domMount((input: HTMLInputElement) => {
  if (focusLauncherAddress) {
    focusLauncherAddress = false
    perform(() => { input.focus(); input.select() })
  }
})
function addressShortcut(event: KeyboardEvent) {
  const model = owner.read()
  if (!model.state || event.defaultPrevented || !event.ctrlKey || event.altKey || event.metaKey || event.key.toLowerCase() !== 'l') return
  event.preventDefault(); event.stopPropagation()
  const focused = model.state.windows.find(item => item.id === model.state?.focused && item.role === 'browser' && !item.closing)
  const input = focused && Array.from(document.querySelectorAll<HTMLInputElement>('.browser-address input'))
    .find(element => element.getAttribute('data-window-id') === focused.id)
  if (input) { perform(() => { input.focus(); input.select() }); return }
  focusLauncherAddress = true
  const address = model.launcher && document.getElementById('address') as HTMLInputElement | null
  if (address) {
    focusLauncherAddress = false
    perform(() => { address.focus(); address.select() })
  } else owner.patch({ displaysOpen: false, launcher: true, wifiOpen: false, serverOpen: false })
}
function applyTheme(theme: Theme) {
  const resolved = resolveTheme(theme, (systemPreference?.matches ?? false))
  if (document.documentElement.getAttribute('data-theme') !== resolved)
    document.documentElement.setAttribute('data-theme', resolved)
}
function selectTheme(theme: Theme) {
  if (!perform(() => accepted(bridge().setTheme(theme.palette, theme.mode)))) return
  applyTheme(theme); owner.patch({ theme })
  try { writeTheme(window.localStorage, theme) } catch { /* Session selection still applies. */ }
}
function bounds(id: string, r: Rect) { accepted(bridge().setBounds(id, r.x, r.y, r.width, r.height)) }
function desktopMenu(event: MouseEvent) {
  event.preventDefault()
  openMenu(event.clientX, event.clientY, [
    { id: 1, label: 'Applications' },
    { id: 2, label: 'Tile windows' },
    { id: 3, label: 'Restore layout', disabled: !layout.hasFloating() },
  ], id => { if (id === 1) toggleLauncher(); if (id === 2) workspace(false); if (id === 3) workspace(true) })
}
function windowMenu(event: MouseEvent, item: WindowRecord) {
  event.preventDefault(); event.stopPropagation()
  openMenu(event.clientX, event.clientY, [
    { id: 1, label: 'Maximize / restore', disabled: item.closing },
    { id: 2, label: 'Close', disabled: item.closing },
  ], id => { if (id === 1) maximize(item.id); if (id === 2) perform(() => accepted(bridge().close(item.id))) })
}
function maximize(id: string) {
  if (!focus(id)) return
  perform(() => {
    const state = bridge().snapshot(), item = state.windows.find(w => w.id === id)
    if (!item || item.closing) return
    layout.maximize(item, outputFor(item.bounds, state), r => bounds(id, r)); refresh()
  })
}
function moveWindow(index: number) {
  perform(() => {
    const state = bridge().snapshot()
    const item = state.windows.find(window => window.id === owner.read().activeWindow && !window.closing)
    const output = state.outputs?.[index]
    if (item && output) {
      bounds(item.id, moveToOutput(item.bounds, outputFor(item.bounds, state), output))
      focus(item.id)
    }
  })
}
function workspace(restore: boolean) {
  const ok = perform(() => {
    const state = bridge().snapshot()
    if (restore) layout.restore(state, bounds); else layout.tile(state, bounds)
  })
  // Partial admission is visible in the native snapshot and remains restorable.
  const error = owner.read().error
  refresh(); owner.patch({ canRestore: layout.hasFloating(), ...(!ok ? { error } : {}) })
}
function dismissLauncher(event: KeyboardEvent) {
  if (event.key === 'Escape' && (owner.read().displaysOpen || owner.read().launcher || owner.read().wifiOpen || owner.read().serverOpen)) { event.preventDefault(); focusLauncherAddress = false; owner.patch({ displaysOpen: false, launcher: false, wifiOpen: false, serverOpen: false }) }
}
function toggleLauncher() { focusLauncherAddress = false; owner.patch({ displaysOpen: false, launcher: !owner.read().launcher, wifiOpen: false, serverOpen: false }) }
function toggleServer() { focusLauncherAddress = false; owner.patch({ displaysOpen: false, wifiOpen: false, serverOpen: !owner.read().serverOpen, launcher: false }) }
function readConnection(): { connection: ConnectionSnapshot | null; connectionReadError: string } {
  try { return { connection: window.derpConnection?.getConnection() ?? null, connectionReadError: '' } }
  catch (error) { return { connection: null, connectionReadError: connectionError(error) } }
}
function refreshConnection() {
  const state = readConnection(), current = owner.read()
  owner.patch({ ...state, ...(!current.serverDirty && state.connection?.selected?.kind === 'external' ? { serverOrigin: state.connection.selected.origin } : {}) })
}
function serverAction(action: (connection: ConnectionBridge) => ConnectionSnapshot) {
  perform(() => {
    if (!window.derpConnection) throw new Error('NativeConnectionError')
    const connection = action(window.derpConnection)
    owner.patch({ connection, serverError: '', connectionReadError: '' })
    refresh()
  }, error => {
    // Rejected admission keeps the native selection. Read its error/state if
    // available, while retaining the user's entered address for a retry.
    owner.patch({ ...readConnection(), serverError: connectionError(error) })
  })
}
function selectInOs() {
  const state = readConnection()
  owner.patch(state)
  if (!canSelectInOs(state.connection)) return
  serverAction(connection => connection.selectInOs())
}
function publishRegions() {
  const state = owner.read().state
  if (!state || document.querySelector('.desktop')?.getAttribute('data-layout-revision') !== state.layoutRevision) return
  const decoration = state.windows.find(window => window.id === state.surfaceWindowId)
  const output = decoration ? decoration.bounds : state.output
  const regions: (Rect & { target: number })[] = []
  for (const element of promotedElements) {
    const b = element.getBoundingClientRect()
    const x = Math.max(0, Math.floor(b.left)), y = Math.max(0, Math.floor(b.top))
    const right = Math.min(output.width, Math.ceil(b.right)), bottom = Math.min(output.height, Math.ceil(b.bottom))
    if (right > x && bottom > y) regions.push({ x, y, width: right - x, height: bottom - y, target: 0 })
  }
  if (decoration) {
    // Local coordinates and actions belong to the same immutable raster commit.
    // Later controls override the title's default move action at hit testing.
    for (const [target, selector] of [[100, '.titlebar'], [101, '.resize-handle'], [104, '.browser-controls'], [103, '.maximize'], [102, '.close']] as const) {
      for (const element of document.querySelectorAll<HTMLElement>(selector)) {
        const b = element.getBoundingClientRect()
        if (b.width > 0 && b.height > 0) regions.push({ x: Math.floor(b.left), y: Math.floor(b.top), width: Math.ceil(b.width), height: Math.ceil(b.height), target })
      }
    }
  }
  // These stable semantic targets travel with the raster, not the current DOM.
  for (const [target, selector] of [[1, '#address'], [2, '[data-application="derp"]'], [3, '.launcher-toggle'], [4, '.display-settings']] as const) {
    const element = document.querySelector<HTMLElement>(selector)
    if (!element || element.hasAttribute('disabled')) continue
    const b = element.getBoundingClientRect()
    if (b.width > 0 && b.height > 0) regions.push({ x: Math.floor(b.left), y: Math.floor(b.top), width: Math.ceil(b.width), height: Math.ceil(b.height), target })
  }
  const signature = state.layoutRevision + ':' + regions.map(r => `${r.target},${r.x},${r.y},${r.width},${r.height}`).join(';')
  if (signature === regionSignature) return
  perform(() => { if (bridge().commitFrame(state.layoutRevision, regions)) regionSignature = signature })
}
const promotedSurface = domMount((element: HTMLElement) => {
  promotedElements.add(element)
  const observer = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(publishRegions)
  observer?.observe(element)
  publishRegions()
  return () => { observer?.disconnect(); promotedElements.delete(element); publishRegions() }
})
function launch(action: () => boolean, message: string) {
  perform(() => { accepted(action(), message); focusLauncherAddress = false; owner.patch({ displaysOpen: false, launcher: false, error: '' }); refresh() })
}
function openBrowser(url: string) { launch(() => bridge().createBrowser(url), 'The browser could not be opened') }
function openApplication() {
  launch(() => {
    // Old images without the optional bridge retain their existing launch path.
    // An installed bridge must provide a fresh admissible native snapshot.
    const state = readConnection(); owner.patch(state)
    if (!canLaunchApplication(state.connection, window.derpConnection !== undefined)) return false
    return bridge().openApplication('derp')
  }, 'The application could not be opened')
}
function focus(id: string) { return perform(() => accepted(bridge().focus(id))) && refresh() }
const position = (r: Rect) => ({ left: r.x, top: r.y, width: r.width, height: r.height })
const key = (r: Rect) => `${r.x},${r.y},${r.width},${r.height}`
const App = view<Model>(model => {
  const state = model.state
  if (!state) return <main class="connection"><span class="brand">AluminOS</span><p role="status">{model.error || 'Connecting to your desktop…'}</p></main>
  const decoration = state.windows.find(window => window.id === state.surfaceWindowId)
  return <main class="desktop" aria-label="AluminOS desktop" data-layout-revision={state.layoutRevision}>
    {!decoration ? list([{ x: 0, y: 0, width: state.output.width, height: state.output.height }], key, region => <div class="wallpaper" style={position(region)} onContextMenu={desktopMenu} />) : null}
    {list(decoration ? decorationChrome(decoration) : [], piece => piece.id, piece => <div class="chrome-slice" style={position(piece.region)} use={promotedSurface}>
      {piece.type === 'title' ? <div onContextMenu={(event: MouseEvent) => windowMenu(event, piece.item)} class={`titlebar ${state.focused === piece.item.id ? 'focused' : ''}`} style={{ left: piece.item.bounds.x - piece.region.x, top: piece.item.bounds.y - piece.region.y, width: piece.item.bounds.width }} onDblClick={(e: MouseEvent) => { if (!(e.target as Element).closest('button, input, form')) maximize(piece.item.id) }}>
        <span class="window-mark" title={piece.item.title}><Icon name={piece.item.role === 'browser' ? 'browser' : 'app'} /></span>
        {piece.item.role === 'browser' ? <div class="browser-controls" onPointerDown={(e: PointerEvent) => e.stopPropagation()}>
          <button class="history" aria-label={`Back in ${piece.item.title || 'browser'}`} disabled={piece.item.canGoBack === false} onClick={() => perform(() => accepted(bridge().back(piece.item.id)))}><Icon name="back" /></button>
          <button class="history" aria-label={`Forward in ${piece.item.title || 'browser'}`} disabled={piece.item.canGoForward === false} onClick={() => perform(() => accepted(bridge().forward(piece.item.id)))}><Icon name="forward" /></button>
          <form class="browser-address" onSubmit={(e: SubmitEvent) => { e.preventDefault(); perform(() => {
            accepted(bridge().navigate(piece.item.id, owner.read().drafts[piece.item.id] ?? piece.item.url))
            const drafts = { ...owner.read().drafts }; delete drafts[piece.item.id]; owner.patch({ drafts }); refresh()
          }) }}>
            <input type="url" data-window-id={piece.item.id} aria-label={`Address for ${piece.item.title || 'browser'}`} value={model.drafts[piece.item.id] ?? piece.item.url} onInput={(e: Event) => owner.patch({ drafts: { ...owner.read().drafts, [piece.item.id]: (e.target as HTMLInputElement).value } })} required />
            <button type="button" class="reload" aria-label={`Reload ${piece.item.title || 'browser'}`} onClick={() => perform(() => accepted(bridge().reload(piece.item.id)))}><Icon name="reload" /></button>
          </form>
        </div> : <span class="window-title">{piece.item.title || 'Application'}</span>}
        <button class="maximize" aria-label={`${layout.isMaximized(piece.item, outputFor(piece.item.bounds, state)) ? 'Restore' : 'Maximize'} ${piece.item.title || 'window'}`} disabled={piece.item.closing} onPointerDown={(e: PointerEvent) => e.stopPropagation()} onClick={() => maximize(piece.item.id)}><Icon name={layout.isMaximized(piece.item, outputFor(piece.item.bounds, state)) ? 'restore' : 'maximize'} /></button>
        <button class="close" aria-label={`Close ${piece.item.title || 'window'}`} disabled={piece.item.closing} onPointerDown={(e: PointerEvent) => e.stopPropagation()} onClick={() => perform(() => { accepted(bridge().close(piece.item.id)); refresh() })}>{piece.item.closing ? '...' : <Icon name="close" />}</button>
      </div> : <div class="resize-handle" role="separator" aria-label={`Resize ${piece.item.title || 'window'}`} />}
    </div>)}
    {!decoration ? <><header class="panel" use={promotedSurface}><button class="launcher-toggle" aria-expanded={model.launcher} onClick={toggleLauncher}><span class="brand-mark">A</span>AluminOS<span class="chevron"><Icon name="down" /></span></button>
      <nav class="tasks" aria-label="Open windows">{list(model.tasks, item => item.id, item => <button class={`task ${state.focused === item.id ? 'selected' : ''}`} data-window-id={item.id} disabled={item.closing} onClick={() => focus(item.id)}>{item.title || 'Untitled'}</button>)}</nav>
      {state.wifi && <button class="wifi-toggle" aria-expanded={model.wifiOpen} onClick={() => owner.patch({ displaysOpen: false, wifiOpen: !model.wifiOpen, wifiIndex: null, wifiMessage: '', serverOpen: false, launcher: false })}>Wi-Fi</button>}
      <button class="server-toggle" aria-expanded={model.serverOpen} onClick={toggleServer}>Server</button>
      <div class="workspace-actions" aria-label="Workspace layout"><button onClick={() => workspace(false)} disabled={!state.windows.some(w => !w.closing)}>Tile windows</button><button onClick={() => workspace(true)} disabled={!model.canRestore}>Restore layout</button></div>
      {((state.outputs?.length ?? 0) > 1 || state.outputs?.some(o => (o.refreshOptions?.length ?? 0) > 1)) && <button class="display-settings" aria-expanded={model.displaysOpen} onClick={() => owner.patch({ displaysOpen: !model.displaysOpen, launcher: false, wifiOpen: false, serverOpen: false })}>Displays</button>}
      <span class="system-status">{state.output.width} × {state.output.height}</span>
    </header>
    {model.displaysOpen && <section class="server-panel" aria-label="Displays" use={promotedSurface}>
      {state.outputs?.map((output, index) => <fieldset><legend>Display {index + 1} · {output.width} × {output.height}</legend>
        {(output.refreshOptions ?? []).map(rate => <button use={promotedSurface} data-rate={rate} aria-pressed={output.refreshMilliHz === rate} disabled={output.refreshMilliHz === rate} onClick={() => perform(() => accepted(bridge().selectRefresh?.(index,rate) === true, 'Display mode request declined'))}>{Number((rate / 1000).toFixed(2))} Hz</button>)}
        {model.activeWindow && <button use={promotedSurface} data-destination={index} onClick={() => moveWindow(index)}>Move window here</button>}
      </fieldset>)}
    </section>}
    {model.launcher ? <section class="launcher" aria-label="Applications" use={promotedSurface}><div class="section-label">YOUR WORKSPACE</div><h1>A place to begin.</h1><p>Open an app or explore the web.</p><button class="app-tile" onClick={() => openBrowser('https://ladybird.org')}><span class="app-icon"><Icon name="browser" /></span><span><strong>Ladybird</strong><small>Explore the web</small></span><span><Icon name="external" /></span></button><button class="app-tile" data-application="derp" disabled={!canLaunchApplication(model.connection, window.derpConnection !== undefined)} onClick={openApplication}><span class="app-icon"><Icon name="app" /></span><span><strong>Derp Media Server</strong><small>Browse your library</small></span><span><Icon name="external" /></span></button><button class="app-tile" data-application="camera" onClick={() => launch(() => bridge().openApplication('camera'), 'Camera could not be opened')}><span class="app-icon"><Icon name="app" /></span><span><strong>Camera</strong></span><span><Icon name="external" /></span></button><button class="app-tile" data-application="vkquake" onClick={() => launch(() => bridge().openApplication('vkquake'), 'vkQuake could not be opened')}><span class="app-icon"><Icon name="app" /></span><span><strong>vkQuake</strong></span><span><Icon name="external" /></span></button><form onSubmit={(e: SubmitEvent) => { e.preventDefault(); openBrowser(owner.read().address) }}><label for="address">Open an address</label><div class="address-row"><input id="address" type="url" use={launcherAddressMount} value={model.address} onInput={(e: Event) => owner.patch({ address: (e.target as HTMLInputElement).value })} required /><button type="submit" aria-label="Open address"><Icon name="external" /></button></div></form><section class="theme-settings" aria-label="Appearance"><fieldset><legend>Palette</legend><div class="theme-options">{(['default', 'caffeine', 'cosmic-night'] as const).map(palette => <button type="button" data-palette={palette} aria-pressed={model.theme.palette === palette} onClick={() => selectTheme({ ...owner.read().theme, palette })}>{palette === 'cosmic-night' ? 'Cosmic Night' : palette === 'caffeine' ? 'Caffeine' : 'Default'}</button>)}</div></fieldset><fieldset><legend>Appearance</legend><div class="theme-options">{(['dark', 'light', 'system'] as const).map(mode => <button type="button" data-mode={mode} aria-pressed={model.theme.mode === mode} onClick={() => selectTheme({ ...owner.read().theme, mode })}>{mode === 'dark' ? 'Dark' : mode === 'light' ? 'Light' : 'System'}</button>)}</div></fieldset></section><div class="launcher-footer">{state.windows.length} open windows</div></section> : null}
    {model.wifiOpen && state.wifi ? <section class="server-panel" aria-label="Wi-Fi networks" use={promotedSurface}>
      <h1>Wi-Fi networks</h1>
      {state.wifi.length ? <ul>{state.wifi.map((network, index) => <li><button type="button" disabled={!network.personal} aria-pressed={model.wifiIndex === index} onClick={() => owner.patch({ wifiIndex: index, wifiMessage: '' })}>{network.ssid || network.bssid} · Channel {network.channel}</button></li>)}</ul> : <p>No networks found.</p>}
      {model.wifiIndex !== null ? <form onSubmit={(event: SubmitEvent) => {
        event.preventDefault()
        const input = (event.currentTarget as HTMLFormElement).querySelector<HTMLInputElement>('input')!
        const index = owner.read().wifiIndex
        const accepted = index !== null && bridge().connectWifi?.(index, input.value)
        input.value = ''
        owner.patch({ wifiMessage: accepted ? 'Connection requested.' : 'Could not start the connection.' })
      }}><label for="wifi-password">Network password</label><input id="wifi-password" type="password" autocomplete="off" required minLength={8} maxLength={64} /><button type="submit">Connect</button></form> : null}
      {model.wifiMessage ? <p role="status">{model.wifiMessage}</p> : null}
    </section> : null}
    {model.serverOpen ? <section class="server-panel" aria-label="Application server" use={promotedSurface}>
      <h1>Application server</h1>
      {model.connection ? <div data-connection-generation={model.connection.generation} data-connection-state={model.connection.state} aria-live="polite"><p class="connection-status"><span class="connection-dot" data-state={model.connection.switching ? 'switching' : model.connection.state} aria-hidden="true" />{connectionStatus(model.connection)}</p><p class="server-selection">{serverName(model.connection.selected)}</p></div> : <p role="status">Server controls are not available.</p>}
      <form onSubmit={(event: SubmitEvent) => { event.preventDefault(); serverAction(connection => connection.connectExternal(owner.read().serverOrigin.trim())) }}><label for="server-origin">External server</label><input id="server-origin" type="url" value={model.serverOrigin} onInput={(event: Event) => owner.patch({ serverOrigin: (event.target as HTMLInputElement).value, serverDirty: true })} placeholder="https://media.example.com" required disabled={!model.connection || model.connection.switching} /><p class="server-hint">HTTPS with a DNS name</p><button class="connect-server" type="submit" disabled={!model.connection || model.connection.switching}>Connect</button></form>
      <div class="server-actions"><button type="button" onClick={() => serverAction(connection => connection.retry())} disabled={!model.connection?.selected || model.connection.switching}>Retry</button><button type="button" onClick={() => serverAction(connection => connection.disconnect())} disabled={!model.connection || model.connection.switching || model.connection.state === 'disconnected'}>Disconnect</button></div>
      <button class="in-os-server" type="button" disabled={!canSelectInOs(model.connection)} onClick={selectInOs}>In AluminOS{model.connection?.inOsAvailable === true ? '' : ' (unavailable)'}</button>
      {model.serverError || model.connectionReadError || model.connection?.error ? <p class="server-error" role="alert">{model.serverError || model.connectionReadError || connectionError(model.connection?.error)}</p> : null}
      {model.connectionReadError ? <button class="refresh-server" type="button" onClick={refreshConnection}>Refresh status</button> : null}
    </section> : null}
    {model.error ? <aside class="error" role="alert" use={promotedSurface}><span>{model.error}</span><button onClick={() => owner.patch({ error: '' })} aria-label="Dismiss error">×</button></aside> : null}
    </> : null}
  </main>
})
// The embedding installs document-scoped native methods after load completion.
// Let this module finish so waiting for those methods cannot hold up that load.
function startNativeSurface() {
  if (!window.aluminosShell && !window.aluminosMenu) return
  document.removeEventListener('aluminos-native-ready', startNativeSurface)
  if (mountMenu()) return
  Effect.runFork(Effect.scoped(Effect.gen(function* () {
  const root = document.getElementById('root')
  if (!root) throw new Error('Missing shell root')
  yield* Effect.addFinalizer(() => owner.close())
  yield* Effect.acquireRelease(Effect.sync(() => {
    // Mutation observers run at the microtask checkpoint before rendering.
    // Measure the applied DOM, including moves that do not trigger ResizeObserver.
    const observer = new MutationObserver(publishRegions)
    observer.observe(root, { subtree: true, childList: true, attributes: true })
    window.addEventListener('aluminos-shell-state', refresh)
    window.addEventListener('resize', publishRegions)
    window.addEventListener('keydown', addressShortcut, true)
    window.addEventListener('keydown', dismissLauncher)
    systemPreference = window.matchMedia('(prefers-color-scheme: dark)')
    systemPreference.addEventListener('change', systemThemeChanged)
    return observer
  }), observer => Effect.sync(() => {
    observer.disconnect()
    window.removeEventListener('aluminos-shell-state', refresh)
    window.removeEventListener('resize', publishRegions)
    window.removeEventListener('keydown', addressShortcut, true)
    window.removeEventListener('keydown', dismissLauncher)
    systemPreference?.removeEventListener('change', systemThemeChanged)
    systemPreference = undefined
    focusLauncherAddress = false
    }))
  let theme = DEFAULT_THEME
  try { theme = readTheme(window.localStorage) } catch { /* Opaque document storage. */ }
  applyTheme(theme); owner.patch({ theme })
  if (!bridge().snapshot().surfaceWindowId) perform(() => accepted(bridge().setTheme(theme.palette, theme.mode)))
  refresh()
  yield* makeMount(root, App, owner.source)
  return yield* Effect.never
})))
}
document.addEventListener('aluminos-native-ready', startNativeSurface)

function systemThemeChanged() { applyTheme(owner.read().theme) }
