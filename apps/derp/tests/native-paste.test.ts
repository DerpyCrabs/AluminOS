import { test, expect } from 'bun:test'
import { pathToFileURL } from 'node:url'
const source = process.env.DERP_TEST_REFERENCE
if (!source) throw new Error('Dedicated reference required')
const { pasteDesktopFiles } = await import(pathToFileURL(source + '/src/desktop/aluminos-native-paste.ts').href)
const { flushDesktopClose } = await import(pathToFileURL(source + '/src/desktop/close-handlers.ts').href)
const { Effect } = await import(pathToFileURL(source + '/node_modules/effect/dist/index.js').href)
const complete = { status: 'completed', completed: 1, skipped: 0, errors: [] }
function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((done) => { resolve = done })
  return { promise, resolve }
}
function setup(snapshot = { paths: ['Source/notes.txt'], generation: '18446744073709551615', cut: true }, hasFiles = true) {
  const calls: unknown[] = []
  const bridge = {
    paste: async () => 99,
    hasFileClipboard: async () => hasFiles,
    readFileClipboard: async () => snapshot,
    completeFileClipboard: async (...args: unknown[]) => { calls.push(args) },
  }
  const priorWindow = globalThis.window, priorFetch = globalThis.fetch
  ;(globalThis as any).window = { derpDesktop: bridge }
  Object.freeze(bridge) // Matches the native factory's non-writable method descriptors.
  const paste = (directory: string) => pasteDesktopFiles(bridge, directory, () => {})
  return { bridge, paste, calls, cleanup: () => { globalThis.fetch = priorFetch; (globalThis as any).window = priorWindow } }
}
test('cross-window cut waits for the actual host job and close flush before clearing the exact opaque generation', async () => {
  const state = setup(), entered = deferred<void>(), response = deferred<Response>()
  const requests: unknown[] = []
  globalThis.fetch = async (url, options) => {
    requests.push([url, options?.method ?? 'GET', options?.body && JSON.parse(String(options.body))])
    if (url === '/api/file-jobs') return Response.json({ id: 'job/1' })
    entered.resolve(); return response.promise
  }
  try {
    const pending = state.paste('Destination')
    await entered.promise
    let flushed = false
    const flush = Effect.runPromise(flushDesktopClose()).then(() => { flushed = true })
    await Promise.resolve(); expect(flushed).toBe(false); expect(state.calls).toEqual([])
    response.resolve(Response.json(complete))
    expect(await pending).toBe(1); await flush
    expect(state.calls).toEqual([['18446744073709551615', true]])
    expect(requests).toEqual([
      ['/api/file-jobs', 'POST', { operation: 'move', paths: ['Source/notes.txt'], destination: 'Destination' }],
      ['/api/file-jobs/job%2F1', 'GET', undefined],
    ])
  } finally { state.cleanup() }
})
test('failed transfer vetoes an in-flight close and preserves cut; later retry completes', async () => {
  const state = setup(), entered = deferred<void>(), response = deferred<Response>()
  let fail = true
  globalThis.fetch = async (url) => {
    if (url === '/api/file-jobs') return Response.json({ id: 'job' })
    if (fail) { entered.resolve(); return response.promise }
    return Response.json(complete)
  }
  try {
    const pending = state.paste('Destination'); await entered.promise
    const flush = Effect.runPromise(flushDesktopClose())
    // Observe both rejections before releasing the held response.
    const rejected = Promise.all([pending, flush].map((promise) => promise.then(() => { throw new Error('Expected transfer failure') }, (error) => error)))
    response.resolve(Response.json({ ...complete, status: 'failed', errors: [{ path: 'Source/notes.txt', message: 'disk full' }] }))
    const errors = await rejected; errors.forEach((error) => expect(String(error)).toContain('disk full')); expect(state.calls).toEqual([['18446744073709551615', false]])
    fail = false; expect(await state.paste('Destination')).toBe(1)
    expect(state.calls.at(-1)).toEqual(['18446744073709551615', true])
    await Effect.runPromise(flushDesktopClose())
  } finally { state.cleanup() }
})
test('copy, skipped and cancelled jobs never report false cut success; malformed snapshots do not submit', async () => {
  for (const status of ['completed', 'cancelled', 'unknown']) {
    const state = setup({ paths: ['Source/notes.txt'], generation: '7', cut: false })
    const requests: unknown[] = []
    globalThis.fetch = async (url, options) => {
      if (url === '/api/file-jobs') { requests.push(JSON.parse(String(options?.body))); return Response.json({ id: 'job' }) }
      return Response.json({ ...complete, status, skipped: status === 'completed' ? 1 : 0 })
    }
    try {
      await expect(state.paste('Destination')).rejects.toBeDefined()
      expect(state.calls).toEqual([['7', false]])
      expect(requests).toEqual([{ operation: 'copy', paths: ['Source/notes.txt'], destination: 'Destination' }])
    } finally { state.cleanup() }
  }
  const state = setup({ paths: [], generation: '7', cut: true })
  globalThis.fetch = async () => { throw new Error('must not submit') }
  try { await expect(state.paste('Destination')).rejects.toThrow('Invalid native file clipboard'); expect(state.calls).toEqual([]) }
  finally { state.cleanup() }
})
test('frozen native methods stay untouched; legacy Qt paste is unchanged and empty clipboard is a no-op', async () => {
  const legacy = Object.freeze({ paste: async () => 99 })
  const previous = legacy.paste; expect(await pasteDesktopFiles(legacy, 'Destination', () => {})).toBe(99); expect(legacy.paste).toBe(previous)
  const state = setup(undefined, false)
  globalThis.fetch = async () => { throw new Error('must not submit') }
  try { expect(await state.paste('Destination')).toBe(0); expect(state.calls).toEqual([]) }
  finally { state.cleanup() }
})
test('queued and conflict jobs keep clipboard and close pending until the server resolves them', async () => {
  const state = setup(), statuses = ['queued', 'conflict', 'completed']
  let polls = 0
  globalThis.fetch = async (url) => {
    if (url === '/api/file-jobs') return Response.json({ id: 'job' })
    return Response.json({ ...complete, completed: 0, status: statuses[polls++] })
  }
  try {
    expect(await state.paste('Destination')).toBe(1)
    expect(polls).toBe(3); expect(state.calls).toEqual([['18446744073709551615', true]])
  } finally { state.cleanup() }
})
