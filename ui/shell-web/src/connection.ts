export type ServerChoice = { readonly kind: 'external'; readonly origin: string } | { readonly kind: 'in-os' }
export interface ConnectionSnapshot {
  readonly generation: string
  readonly state: 'disconnected' | 'connecting' | 'connected' | 'failed'
  readonly selected: ServerChoice | null
  readonly pending: ServerChoice | null
  readonly switching: boolean
  readonly error: string | null
  // Older native bridges omit this capability; absence means unavailable.
  readonly inOsAvailable?: boolean
}
export interface ConnectionBridge {
  getConnection(): ConnectionSnapshot
  connectExternal(origin: string): ConnectionSnapshot
  disconnect(): ConnectionSnapshot
  retry(): ConnectionSnapshot
  selectInOs(): ConnectionSnapshot
}
export function serverName(choice: ServerChoice | null): string {
  return choice?.kind === 'external' ? choice.origin : choice?.kind === 'in-os' ? 'In AluminOS' : 'No server selected'
}
export function connectionStatus(snapshot: ConnectionSnapshot): string {
  if (snapshot.switching) return snapshot.pending ? `Switching to ${serverName(snapshot.pending)}…` : 'Disconnecting…'
  return { disconnected: 'Disconnected', connecting: 'Connecting…', connected: 'Connected', failed: 'Connection failed' }[snapshot.state]
}
export function canLaunch(snapshot: ConnectionSnapshot): boolean {
  return !snapshot.switching && (snapshot.state === 'connecting' || snapshot.state === 'connected')
}
export function canLaunchApplication(snapshot: ConnectionSnapshot | null, bridgeInstalled: boolean): boolean {
  return !bridgeInstalled || (snapshot !== null && canLaunch(snapshot))
}
export function canSelectInOs(snapshot: ConnectionSnapshot | null): boolean {
  return snapshot?.inOsAvailable === true && !snapshot.switching
}
const errors: Readonly<Record<string, string>> = {
  InvalidOrigin: 'Enter a server origin such as https://media.example.com.',
  UnsupportedTransport: 'Use an HTTPS server with a DNS name.',
  InOsUnavailable: 'The server inside AluminOS is not available yet.',
  Busy: 'A server change is already in progress.',
  NotDrained: 'Waiting for open applications to close.',
  CloseVeto: 'An application prevented the server change.',
  Capacity: 'There is not enough memory to change servers.',
  Stale: 'The server changed; try again.',
  Exhausted: 'The server session could not be renewed.',
  Transport: 'The server connection failed.',
}
export function connectionError(error: unknown): string {
  const code = String(error).split(':').at(-1)?.trim() ?? ''
  return errors[code] ?? 'The server could not complete that action.'
}
