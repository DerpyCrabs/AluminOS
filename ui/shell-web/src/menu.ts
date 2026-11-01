import { resolveTheme, type Theme } from './theme'
export interface MenuItem { id: number; label: string; disabled?: boolean; children?: readonly MenuItem[] }
interface MenuSnapshot { palette: Theme['palette']; mode: Theme['mode']; items: readonly (MenuItem & { submenu: boolean })[] }
export interface MenuBridge {
  open(x: number, y: number, items: readonly MenuItem[]): string | null
  snapshot(): MenuSnapshot | null
  choose(id: number, rowY: number): boolean
  ready(): boolean
  dismiss(): boolean
}
declare global { interface Window { aluminosMenu?: MenuBridge } }
const pending = new Map<string, (id: number) => void>()
window.addEventListener('aluminos-menu', event => {
  const { token, id } = (event as CustomEvent<{ token: string; id: number }>).detail
  const callback = pending.get(token); pending.delete(token); callback?.(id)
})
export function openMenu(x: number, y: number, items: readonly MenuItem[], selected: (id: number) => void) {
  const token = window.aluminosMenu?.open(Math.round(x), Math.round(y), items)
  if (token) pending.set(token, selected)
  return !!token
}
export function menuStep(items: readonly { disabled?: boolean }[], current: number, direction: number) {
  for (let offset = 1; offset <= items.length; ++offset) {
    const index = (current + direction * offset + items.length * 2) % items.length
    if (!items[index].disabled) return index
  }
  return -1
}
/** A menu is a normal local-coordinate document, with no window placement JS. */
export function mountMenu(): boolean {
  const api = window.aluminosMenu, snapshot = api?.snapshot()
  if (!api || !snapshot) return false
  document.documentElement.setAttribute('data-theme', resolveTheme(snapshot, window.matchMedia('(prefers-color-scheme: dark)').matches))
  const root = document.getElementById('root')!
  const menu = document.createElement('div'); menu.className = 'context-menu'; menu.role = 'menu'; menu.tabIndex = -1
  let current = -1, prefix = '', prefixAt = 0
  const buttons: HTMLButtonElement[] = []
  function focus(index: number) {
    if (index < 0) return
    current = index; buttons[index].focus(); buttons[index].scrollIntoView({ block: 'nearest' })
  }
  function choose(index: number) {
    const item = snapshot!.items[index]
    if (!item || item.disabled) return
    api!.choose(item.id, Math.round(buttons[index].getBoundingClientRect().top))
  }
  snapshot.items.forEach((item, index) => {
    const button = document.createElement('button'); button.type = 'button'; button.role = 'menuitem'
    button.disabled = !!item.disabled; button.tabIndex = -1; button.textContent = item.label
    button.dataset.menuId = String(item.id)
    if (item.submenu) {button.setAttribute('aria-haspopup', 'menu'); const arrow = document.createElement('span'); arrow.textContent = '›'; button.append(arrow)}
    button.addEventListener('click', () => choose(index))
    button.addEventListener('pointermove', () => {if (!item.disabled) focus(index)})
    buttons.push(button); menu.append(button)
  })
  menu.addEventListener('contextmenu', event => event.preventDefault())
  // Native seat activation may focus the document before its first key.
  // Menu navigation belongs to the surface, not a transient DOM focus target.
  window.addEventListener('keydown', event => {
    if (event.key === 'ArrowDown') focus(menuStep(snapshot.items, current, 1))
    else if (event.key === 'ArrowUp') focus(menuStep(snapshot.items, current < 0 ? 0 : current, -1))
    else if (event.key === 'Home') focus(menuStep(snapshot.items, -1, 1))
    else if (event.key === 'End') focus(menuStep(snapshot.items, 0, -1))
    else if (event.key === 'Enter' || event.key === ' ' || event.key === 'ArrowRight') choose(current)
    else if (event.key === 'ArrowLeft' || event.key === 'Escape' || event.key === 'Tab') api.dismiss()
    else if (event.key.length === 1 && !event.ctrlKey && !event.altKey && !event.metaKey) {
      const now = performance.now(); prefix = (now - prefixAt < 700 ? prefix : '') + event.key.toLocaleLowerCase(); prefixAt = now
      const index = snapshot.items.findIndex(item => !item.disabled && item.label.toLocaleLowerCase().startsWith(prefix)); focus(index)
    } else return
    event.preventDefault(); event.stopPropagation()
  })
  root.replaceChildren(menu); focus(menuStep(snapshot.items, -1, 1)); if (current < 0) menu.focus()
  if (!api.ready()) throw new Error('Menu surface retired before first publication')
  return true
}
