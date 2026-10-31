import { view } from 'effectweb'

type Name = 'browser' | 'app' | 'back' | 'forward' | 'reload' | 'close' | 'down' | 'external' | 'maximize' | 'restore'
const paths: Record<Name, string> = {
  browser: 'M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0ZM3 12h18M12 3c-5 5-5 13 0 18 5-5 5-13 0-18Z',
  app: 'M4 4h6v6H4ZM14 4h6v6h-6ZM4 14h6v6H4ZM14 14h6v6h-6Z',
  back: 'm15 6-6 6 6 6',
  forward: 'm9 6 6 6-6 6',
  reload: 'M20 4v6h-6M20 10a8 8 0 1 0 .2 5',
  close: 'm6 6 12 12M18 6 6 18',
  down: 'm6 9 6 6 6-6',
  maximize: 'M4 4h16v16H4Z',
  restore: 'M8 4h12v12M4 8h12v12H4Z',
  external: 'M7 7h10v10M7 17 17 7',
}
export const Icon = view<{ readonly name: Name }>(props => (
  <svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
    <path d={paths[props.name]} />
  </svg>
))
