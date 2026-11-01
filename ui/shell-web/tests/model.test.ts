import { test } from 'node:test'
import assert from 'node:assert/strict'
import { desktopRegions, gestureBounds, subtract, taskWindows, visibleChrome, type Rect, type ShellState } from '../src/model.ts'
const rect = (x: number, y: number, width: number, height: number): Rect => ({ x, y, width, height })
const contains = (r: Rect, x: number, y: number) => x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
function state(): ShellState {
  return { revision: '18446744073709551615', layoutRevision: '18446744073709551615', output: { width: 40, height: 70 }, focused: '9007199254740993', windows: [
    { id: '9007199254740993', viewId: '9007199254740995', title: 'One', url: '', bounds: rect(1, 2, 25, 55), role: 'browser', closing: false },
    { id: '9007199254740994', viewId: '9007199254740996', title: 'Two', url: '', bounds: rect(12, 18, 25, 50), role: 'application', closing: false },
  ] }
}
test('overlapping windows expose actual browser body pixels and cover only desktop', () => {
  const s = state(), regions = desktopRegions(s)
  for (let y = 0; y < s.output.height; y++) for (let x = 0; x < s.output.width; x++) {
    const native = s.windows.some(w => contains(rect(w.bounds.x, w.bounds.y + 36, w.bounds.width, w.bounds.height - 36), x, y))
    assert.equal(regions.filter(r => contains(r, x, y)).length, native ? 0 : 1, `${x},${y}`)
  }
})
test('lower window chrome is clipped by upper content and upper title', () => {
  const s = state(), title = { ...s.windows[0].bounds, height: 36 }
  const regions = visibleChrome(s, 0, title)
  for (let y = 0; y < 70; y++) for (let x = 0; x < 40; x++) {
    assert.equal(regions.some(r => contains(r, x, y)), contains(title, x, y) && !contains(s.windows[1].bounds, x, y))
  }
})
test('subtraction handles off-screen, zero-sized and repeated holes without double paint', () => {
  const original = rect(0, 0, 8, 8), hole = rect(-2, 2, 5, 3)
  const regions = subtract(original, [hole, hole, rect(1, 1, 0, 4)])
  for (let y = 0; y < 8; y++) for (let x = 0; x < 8; x++) {
    assert.equal(regions.filter(r => contains(r, x, y)).length, contains(hole, x, y) ? 0 : 1)
  }
})
test('move and resize retain reachable chrome at display edges and tiny outputs', () => {
  assert.deepEqual(gestureBounds(rect(20, 60, 300, 220), -1000, -1000, false, { width: 800, height: 600 }), rect(0, 40, 300, 220))
  assert.deepEqual(gestureBounds(rect(20, 60, 300, 220), 1000, 1000, false, { width: 800, height: 600 }), rect(500, 380, 300, 220))
  assert.deepEqual(gestureBounds(rect(20, 60, 300, 220), -1000, -1000, true, { width: 800, height: 600 }), rect(20, 60, 240, 120))
  assert.deepEqual(gestureBounds(rect(0, 0, 80, 60), -1000, -1000, true, { width: 80, height: 60 }), rect(0, 0, 80, 60))
})
test('task order survives native raises while updating records and removing closed identities', () => {
  const initial = state().windows
  let tasks = taskWindows([], initial)
  const raised = [{ ...initial[1], title: 'Renamed', closing: true }, initial[0]]
  tasks = taskWindows(tasks, raised)
  assert.deepEqual(tasks.map(item => item.id), initial.map(item => item.id))
  assert.equal(tasks[1], raised[0], 'title, closing and current view data come from the latest native snapshot')
  assert.deepEqual(raised.map(item => item.id), [initial[1].id, initial[0].id], 'presentation does not mutate native stack order')
  tasks = taskWindows(tasks, [raised[0]])
  assert.deepEqual(tasks.map(item => item.id), [initial[1].id])
  const reopened = { ...initial[0], viewId: '18446744073709551614' }
  tasks = taskWindows(tasks, [reopened, raised[0]])
  assert.deepEqual(tasks.map(item => item.id), [initial[1].id, initial[0].id])
  assert.equal(tasks[1].viewId, reopened.viewId)
  assert.deepEqual(taskWindows(tasks, []), [])
})
