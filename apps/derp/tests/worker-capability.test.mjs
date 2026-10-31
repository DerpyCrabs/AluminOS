// Execute the unmodified client startup against native capability exposure.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';
import {test} from 'node:test';
const fixture = fs.readFileSync(new URL('./fixtures/unmodified-worker-startup.js', import.meta.url), 'utf8')
  .replaceAll('import.meta.url', '"https://aluminos.test/assets/index-DD3JqQWI.js"');
const installer = fs.readFileSync(new URL('../../../personality/derp-desktop/Bindings.cpp', import.meta.url), 'utf8');

function application(sharedWorker) {
  let starts=0, stops=0, mounts=0;
  const lifetimes=[];
  const events = new EventTarget();
  const lifetime = () => ({dispose(){}});
  function* sync(callback) { return callback(); }
  const sandbox = {
    URL, Set, WeakSet, Math, console, SharedWorker:sharedWorker,
    window:events,
    document:{hidden:false, getElementById(){return {};},
      addEventListener:events.addEventListener.bind(events),
      removeEventListener:events.removeEventListener.bind(events)},
    Vf:()=>({start(){starts++;}, stop(){stops++;}}),
    // Execute the real startup generator in order. These lifetime hooks do not
    // need DOM/media implementations until the app reaches its genuine mount.
    Et:effect=>effect, P:generator=>()=>{for (const _ of generator()) {}}, ht:effect=>effect(),
    rt:function*(){}, z:sync,
    xt:function*(acquire){const value=yield*acquire;lifetimes.push(value);return value;},
    Y:{close(){}}, Le:null, vn:lifetime(), t:lifetime(), Ps:lifetime, z4:lifetime,
    NG:lifetime, PP:lifetime, f:lifetime(), R4:lifetime, fs:lifetime,
    Rl:lifetime(), m:lifetime(), Zl:lifetime, KL:lifetime, D:()=>({source:{}}), T4:{},
    cr:function*(){mounts++;}, Ct:[],
  };
  const context=vm.createContext(sandbox);
  let error;
  try {vm.runInContext(fixture,context);} catch (caught) {error=caught;}
  return {error,starts,mounts,stop:()=>{
    for (const lifetime of lifetimes.reverse()) lifetime.dispose?.();
    return stops;
  }};
}
const unsupported = class {constructor(){throw new DOMException('Shared workers require the native agent scheduler','NotSupportedError');}};

test('exposed native rejecting constructor aborts actual client startup before mount',()=>{
  const result=application(unsupported);
  assert.equal(result.error?.name,'NotSupportedError');
  assert.equal(result.starts,0);
  assert.equal(result.mounts,0);
});

test('native Derp installer advertises no SharedWorker and existing client reaches mount',()=>{
  const start=installer.indexOf('void install_bindings(');
  const body=installer.slice(start,installer.indexOf('\n}',start));
  assert.match(body,/global\.define_direct_property\(key\("SharedWorker"sv\), JS::js_undefined\(\), JS::default_attributes\)/);
  const result=application(undefined);
  assert.equal(result.error,undefined);
  assert.equal(result.starts,1);
  assert.equal(result.mounts,1);
  assert.equal(result.stop(),1);
});
