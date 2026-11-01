import { test } from 'node:test'
import assert from 'node:assert/strict'
import { decorationChrome, taskWindows, type Rect, type ShellState } from '../src/model.ts'
const rect = (x: number, y: number, width: number, height: number): Rect => ({ x, y, width, height })
function state(): ShellState {
  return { revision: '18446744073709551615', layoutRevision: '18446744073709551615', output: { width: 40, height: 70 }, focused: '9007199254740993', windows: [
    { id: '9007199254740993', viewId: '9007199254740995', title: 'One', url: '', bounds: rect(1, 2, 25, 55), role: 'browser', closing: false },
    { id: '9007199254740994', viewId: '9007199254740996', title: 'Two', url: '', bounds: rect(12, 18, 25, 50), role: 'application', closing: false },
  ] }
}
test('decoration geometry is local and preserves editor identity across native movement and resize', () => {
  const window = state().windows[0]
  const first = decorationChrome(window)
  assert.deepEqual(first[0].region, rect(0, 0, 25, 36))
  assert.deepEqual(first[1].region, rect(13, 43, 12, 12))
  assert.deepEqual(decorationChrome({ ...window, bounds: { ...window.bounds, x: 300, y: 400 } }), first)
  const resized = decorationChrome({ ...window, bounds: rect(300, 400, 500, 300) })
  assert.deepEqual(resized.map(piece => piece.id), first.map(piece => piece.id))
  assert.deepEqual(resized[0].region, rect(0, 0, 500, 36))
  assert.deepEqual(resized[1].region, rect(488, 288, 12, 12))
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
