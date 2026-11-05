import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readdir } from 'node:fs/promises'
import { pathToFileURL } from 'node:url'
import { Window } from 'happy-dom'
test('compiled menu paints a local surface, navigates enabled items, and reopens a submenu', async () => {
  const window = new Window({ url: 'https://aluminos.test/menu' }), document = window.document
  document.body.innerHTML = '<div id="root"></div>'
  for (const name of ['window', 'document', 'HTMLElement', 'Element', 'Node', 'Text', 'Comment', 'Event', 'CustomEvent', 'MutationObserver', 'DocumentFragment'])
    Object.defineProperty(globalThis, name, {value: name === 'window' ? window : name === 'document' ? document : (window as any)[name], configurable: true})
  const calls: number[] = []; let dismissed = 0
  const bridge = {
    snapshot: () => ({palette:'default',mode:'dark',items:[{id:1,label:'Unavailable',disabled:true},{id:2,label:'Open'},{id:3,label:'More',submenu:true}]}),
    ready: () => {assert.equal(document.querySelectorAll('[role=menuitem]').length,3);return true},
    choose: (id:number) => {calls.push(id); return true}, dismiss: () => {dismissed++;return true},
  }
  const assets = new URL('../../dist/assets/', import.meta.url), files = await readdir(assets)
  await import(pathToFileURL(new URL(files.find(n => n.endsWith('.js'))!,assets).pathname).href)
  assert.equal(document.getElementById('root')!.childElementCount, 0)
  ;(window as any).aluminosMenu = bridge
  document.dispatchEvent(new window.Event('aluminos-native-ready'))
  document.dispatchEvent(new window.Event('aluminos-native-ready'))
  assert.equal(document.querySelectorAll('[role=menu]').length, 1, 'readiness mounts the menu once')
  const menu = document.querySelector('[role=menu]')!
  assert.ok(menu); assert.equal(document.querySelector('.desktop'),null)
  assert.equal(document.activeElement?.textContent,'Open')
  const key = (key:string) => window.dispatchEvent(new window.KeyboardEvent('keydown',{key,bubbles:true,cancelable:true}))
  key('ArrowDown'); key('ArrowRight'); key('ArrowRight'); assert.deepEqual(calls,[3,3])
  key('ArrowDown'); assert.equal(document.activeElement?.textContent,'Open')
  key('End'); key('Home'); key('Enter'); assert.deepEqual(calls,[3,3,2])
  key('Tab');assert.equal(dismissed,1)
  ;(document.querySelector('[data-menu-id="1"]') as any).click();assert.deepEqual(calls,[3,3,2])
  await window.happyDOM.close()
})
