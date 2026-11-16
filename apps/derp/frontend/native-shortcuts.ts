import type { DesktopBridge } from './bridge'
import { runDesktopOperation } from './operations'

/** Qt supplies these at the window layer. The copied native app supplies them
 * through its typed bridge; legacy Qt keeps its original QShortcut handlers. */
export function registerDesktopShortcuts(bridge: DesktopBridge | undefined, target: Window = window) {
  if (!bridge?.openResolved) return () => undefined
  const listener = (event: KeyboardEvent) => {
    if (event.defaultPrevented || !event.ctrlKey || event.altKey || event.metaKey) return
    const key = event.key.toLowerCase()
    const action = key === 'w' && !event.shiftKey
      ? () => bridge.close()
      : key === 'n' && !event.shiftKey
        ? () => bridge.openRoot()
        : key === 't' && event.shiftKey && bridge.reopenClosed
          ? () => bridge.reopenClosed!()
          : undefined
    if (!action) return
    event.preventDefault()
    event.stopPropagation()
    runDesktopOperation(() => Promise.resolve(action()), target)
  }
  target.addEventListener('keydown', listener, true)
  return () => target.removeEventListener('keydown', listener, true)
}
