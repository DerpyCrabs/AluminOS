import { test } from 'node:test'
import assert from 'node:assert/strict'
import { canLaunch, canLaunchApplication, canSelectInOs, connectionError, connectionStatus, serverName, type ConnectionSnapshot } from '../src/connection.ts'
const snapshot: ConnectionSnapshot = { generation: '18446744073709551614', state: 'connected', selected: { kind: 'external', origin: 'https://media.example.com' }, pending: null, switching: false, error: null }
test('in-OS selection requires an explicit idle native capability', () => {
  assert.equal(canSelectInOs(null), false)
  assert.equal(canSelectInOs(snapshot), false)
  assert.equal(canSelectInOs({ ...snapshot, inOsAvailable: false }), false)
  assert.equal(canSelectInOs({ ...snapshot, inOsAvailable: true }), true)
  assert.equal(canSelectInOs({ ...snapshot, state: 'disconnected', inOsAvailable: true }), true)
  assert.equal(canSelectInOs({ ...snapshot, inOsAvailable: true, switching: true }), false)
})
test('native connection states and pending choice remain distinct from selected server', () => {
  assert.equal(canLaunchApplication(null, true), false)
  assert.equal(canLaunchApplication(null, false), true, 'bridge-absent images retain their existing native admission path')
  assert.equal(canLaunchApplication(snapshot, true), true)
  assert.equal(canLaunchApplication({ ...snapshot, switching: true }, true), false)
  assert.equal(serverName(snapshot.selected), 'https://media.example.com')
  assert.equal(serverName({ kind: 'in-os' }), 'In AluminOS')
  assert.equal(serverName(null), 'No server selected')
  for (const [state, expected] of [['disconnected','Disconnected'],['connecting','Connecting…'],['connected','Connected'],['failed','Connection failed']] as const) {
    const current = { ...snapshot, state }
    assert.equal(connectionStatus(current), expected)
    assert.equal(canLaunch(current), state === 'connecting' || state === 'connected')
    assert.equal(canLaunch({ ...current, switching: true }), false)
  }
  const switching = { ...snapshot, switching: true, pending: { kind: 'external' as const, origin: 'https://next.example.com' } }
  assert.equal(connectionStatus(switching), 'Switching to https://next.example.com…')
  assert.equal(serverName(switching.selected), 'https://media.example.com', 'old native selection stays authoritative during close/drain')
  assert.equal(switching.generation, snapshot.generation, 'presentation does not increment a generation')
  assert.equal(connectionStatus({ ...snapshot, switching: true }), 'Disconnecting…')
})
test('native admission failures have actionable messages and do not invent success', () => {
  assert.match(connectionError(new TypeError('UnsupportedTransport')), /HTTPS.*DNS/)
  assert.match(connectionError('InOsUnavailable'), /not available yet/)
  assert.match(connectionError('CloseVeto'), /prevented/)
  assert.match(connectionError('Capacity'), /memory/)
  assert.match(connectionError('Busy'), /already in progress/)
  assert.match(connectionError('anything else'), /could not complete/)
})
