import { test } from 'node:test'
import assert from 'node:assert/strict'
import { WorkspaceLayout, tileBounds, usableBounds, moveToOutput, outputFor } from '../src/workspace.ts'
import type { Rect, ShellState, WindowRecord } from '../src/model.ts'
const output = { width: 1024, height: 768 }
const one: WindowRecord = { id: '9007199254740993', viewId: '5', title: 'One', url: '', bounds: { x: 80, y: 80, width: 400, height: 300 }, role: 'application', closing: false }
const two: WindowRecord = { ...one, id: '9007199254740994', viewId: '6', bounds: { x: 500, y: 200, width: 400, height: 300 } }
const state = (windows = [one, two]): ShellState => ({ revision: '1', layoutRevision: '1', output, focused: one.id, windows })
test('maximize and restore use actual native geometry, preserving 64-bit identities and failed history', () => {
  const layout = new WorkspaceLayout(), calls: Rect[] = []
  const apply = (r: Rect) => { calls.push(r) }
  layout.maximize(one, output, apply)
  assert.deepEqual(calls.pop(), usableBounds(output))
  const maximized = { ...one, bounds: usableBounds(output) }
  assert.throws(() => layout.maximize(maximized, output, () => { throw Error('Busy') }))
  layout.maximize(maximized, output, apply)
  assert.deepEqual(calls.pop(), one.bounds)
  assert.equal(one.bounds.x, 80, 'no optimistic mutation of native snapshot')
  layout.maximize({ ...one, closing: true }, output, apply)
  assert.equal(calls.length, 0)
})
test('tiling makes all simultaneous views visible with positive content below panel and restores originals', () => {
  const layout = new WorkspaceLayout(), calls: [string, Rect][] = []
  const apply = (id: string, r: Rect) => calls.push([id, r])
  layout.tile(state(), apply)
  assert.deepEqual(calls, [[one.id, { x: 0, y: 40, width: 512, height: 728 }], [two.id, { x: 512, y: 40, width: 512, height: 728 }]])
  assert.equal(layout.hasFloating(), true)
  const tiled = calls.map(([id, bounds]) => ({ ...(id === one.id ? one : two), bounds }))
  calls.length = 0
  layout.tile(state(tiled), apply)
  calls.length = 0
  layout.restore(state(tiled), apply)
  assert.deepEqual(calls, [[one.id, one.bounds], [two.id, two.bounds]])
  assert.equal(layout.hasFloating(), false)
})
test('partial tile rejection stays restorable and closed identities are discarded', () => {
  const layout = new WorkspaceLayout()
  assert.throws(() => layout.tile(state(), id => { if (id === two.id) throw Error('Busy') }))
  const restored: string[] = []
  layout.restore(state(), id => { restored.push(id) })
  assert.deepEqual(restored, [one.id])
  layout.tile(state(), () => {})
  layout.reconcile(state([]))
  assert.equal(layout.hasFloating(), false)
})
test('restore clamps to changed output and explicit movement becomes new floating preference', () => {
  const layout = new WorkspaceLayout()
  layout.tile(state(), () => {})
  const moved = { ...one, bounds: { ...one.bounds, x: 90 } }
  layout.tile(state([moved, two]), () => {})
  const restored: Rect[] = []
  layout.restore({ ...state([moved, two]), output: { width: 320, height: 240 } }, (_, r) => restored.push(r))
  assert.deepEqual(restored[0], { x: 0, y: 40, width: 320, height: 200 })
})
test('integer tile edges cover the usable output for odd counts, rejecting impossible body sizes', () => {
  const windows = Array.from({ length: 7 }, (_, i) => ({ ...one, id: String(i) }))
  const tiles = tileBounds(windows, { width: 801, height: 601 })
  for (let y = 40; y < 601; y++) for (let x = 0; x < 801; x++) {
    assert.equal(tiles.filter(r => x >= r.x && x < r.x+r.width && y >= r.y && y < r.y+r.height).length, 1)
  }
  assert.throws(() => tileBounds(windows, { width: 1, height: 77 }), /too small/)
  assert.deepEqual(tileBounds([], output), [])
})

const monitors = [{ x: 0, y: 0, width: 1920, height: 1280 }, { x: 1920, y: 0, width: 2560, height: 1600 }]
test('maximize selects the actual monitor and restore stays within that monitor', () => {
  const secondary = { ...two, bounds: { x: 2200, y: 80, width: 800, height: 600 } }
  const desktop = { ...state([one, secondary]), output: { width: 4480, height: 1600 }, outputs: monitors }
  assert.equal(outputFor(secondary.bounds, desktop), monitors[1])
  assert.equal(outputFor({ x: 1600, y: 50, width: 640, height: 600 }, desktop), monitors[0])
  assert.equal(outputFor({ x: 200, y: 1400, width: 100, height: 100 }, desktop), monitors[0])
  const layout = new WorkspaceLayout(), calls: Rect[] = []
  layout.maximize(secondary, outputFor(secondary.bounds, desktop), r => calls.push(r))
  assert.deepEqual(calls[0], { x: 1920, y: 40, width: 2560, height: 1560 })
  const maximized = { ...secondary, bounds: calls[0] }
  assert.equal(layout.isMaximized(maximized, outputFor(maximized.bounds, desktop)), true)
  layout.maximize(maximized, outputFor(maximized.bounds, desktop), r => calls.push(r))
  assert.deepEqual(calls[1], secondary.bounds)
})
test('tile groups windows by monitor and preserves their independent restore positions', () => {
  const secondary = { ...two, bounds: { x: 2200, y: 80, width: 800, height: 600 } }
  const desktop = { ...state([one, secondary]), output: { width: 4480, height: 1600 }, outputs: monitors }
  const layout = new WorkspaceLayout(), calls: [string, Rect][] = []
  layout.tile(desktop, (id, r) => calls.push([id, r]))
  assert.deepEqual(calls, [[one.id, usableBounds(monitors[0])], [two.id, usableBounds(monitors[1])]])
  calls.length = 0
  layout.restore(desktop, (id, r) => calls.push([id, r]))
  assert.deepEqual(calls, [[one.id, one.bounds], [two.id, secondary.bounds]])
  const offset = { x: 1920, y: 200, width: 2560, height: 1400 }
  assert.deepEqual(tileBounds([secondary], offset), [{ x: 1920, y: 240, width: 2560, height: 1360 }])
})

test('moving between unequal displays preserves window offset and maximized geometry', () => {
  const a = { x: 0, y: 0, width: 1920, height: 1280 }
  const b = { x: 1920, y: 0, width: 2560, height: 1600 }
  const moved = moveToOutput(one.bounds, a, b)
  assert.deepEqual(moved, { ...one.bounds, x: 2000 })
  assert.deepEqual(moveToOutput(moved, b, a), one.bounds)
  assert.deepEqual(moveToOutput(usableBounds(b), b, a), usableBounds(a))
})
