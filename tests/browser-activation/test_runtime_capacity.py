"""Run the browser's actual executor configuration beyond its inline task count."""
import os
import json
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]

HARNESS = r'''
use aluminos_executor::{NativeServices, Runtime, Task};
use std::{ffi::c_void, sync::{Mutex, atomic::{AtomicBool, AtomicUsize, Ordering}}, thread::{self, ThreadId}};
struct Backend { owner:ThreadId, masked:AtomicBool, ran:Mutex<Vec<usize>>, destroyed:AtomicUsize }
struct Mask<'a>(&'a Backend);
impl Drop for Mask<'_> {fn drop(&mut self){assert!(self.0.masked.swap(false,Ordering::SeqCst));}}
unsafe impl NativeServices for Backend {
    type Mask<'a> = Mask<'a>;
    fn mask(&self)->Mask<'_>{assert!(!self.masked.swap(true,Ordering::SeqCst));Mask(self)}
    fn is_current_context(&self)->bool{self.is_owner_thread()}
    fn is_owner_thread(&self)->bool{thread::current().id()==self.owner}
    fn now_ms(&self)->u64{0}
    fn poll(&self){assert!(!self.masked.load(Ordering::SeqCst));}
    fn wait(&self,_:&std::sync::atomic::AtomicU64,_:u64,_:Option<u64>){panic!("ready timers must not park")}
    fn notify(&self){assert!(!self.masked.load(Ordering::SeqCst));}
    fn fatal(&self)->!{panic!("browser task adoption unexpectedly failed")}
}
struct Capture { backend:&'static Backend, id:usize }
unsafe extern "C" fn run(p:*mut c_void){
    let c=unsafe{&*p.cast::<Capture>()};
    assert!(c.backend.is_owner_thread());assert!(!c.backend.masked.load(Ordering::SeqCst));
    c.backend.ran.lock().unwrap().push(c.id);
}
unsafe extern "C" fn destroy(p:*mut c_void){
    let c=unsafe{Box::from_raw(p.cast::<Capture>())};
    assert!(c.backend.is_owner_thread());assert!(!c.backend.masked.load(Ordering::SeqCst));
    c.backend.destroyed.fetch_add(1,Ordering::SeqCst);
}
fn task(backend:&'static Backend,id:usize)->Task{
    Task{capture:Box::into_raw(Box::new(Capture{backend,id})).cast(),run:Some(run),destroy:Some(destroy)}
}
'''


class BrowserRuntimeCapacity(unittest.TestCase):
    def test_browser_configuration_adopts_more_than_1024_timers_without_inline_callbacks(self):
        guest = (ROOT / 'kernel/src/browser_guest.rs').read_text()
        start = guest.index('    let queue = Box::leak(Box::new(OwnerRuntime::')
        end = guest.index('\n\n    unsafe {owner.activate(queue)};', start)
        constructor = guest[start:end]
        owner = (ROOT / 'kernel/src/browser_owner.rs').read_text()
        capacity = re.search(r'pub const QUEUE_CAPACITY: usize = \d+;', owner).group()
        native = (ROOT / 'kernel/src/browser_http.rs').read_text()
        reservation = '\n'.join(re.findall(
            r'(?:pub\(crate\) )?const (?:REQUESTS|DATA|WS_SLOTS|RESERVATION): usize = [^;]+;', native))
        self.assertEqual(reservation.count(';'), 4)
        output = ROOT / 'target/browser-runtime-integration'
        output.mkdir(parents=True, exist_ok=True)
        environment = dict(os.environ, CARGO_BUILD_JOBS='2')
        directory = Path(tempfile.mkdtemp(prefix='run-', dir=output))
        def execute(command, name):
            (directory / (name + '-command.json')).write_text(json.dumps(command, indent=2) + '\n')
            result = subprocess.run(command, cwd=ROOT, env=environment,
                                    capture_output=True, text=True, timeout=60)
            (directory / (name + '.log')).write_text(result.stdout + result.stderr)
            self.assertEqual(result.returncode, 0, result.stderr[-5000:])
        fixture = directory / 'browser-runtime.rs'
        fixture.write_text(HARNESS + '\n' + capacity + '\nmod browser_http {\n' + reservation + '\n}\n'
            + 'type OwnerRuntime = Runtime<Backend, QUEUE_CAPACITY>;\nfn main(){\n'
            + 'let owner=Box::leak(Box::new(Backend{owner:thread::current().id(),masked:AtomicBool::new(false),ran:Mutex::new(Vec::new()),destroyed:AtomicUsize::new(0)}));\n'
            + constructor + r'''
let foreign=QUEUE_CAPACITY+257;
for id in 0..foreign {unsafe{queue.enqueue_after(0,task(owner,id));}}
let native=if cfg!(feature="test-browser-smp"){browser_http::RESERVATION}else{0};
for id in foreign..foreign+native {
    assert!(unsafe{queue.try_enqueue_native(task(owner,id))}.is_ok(),"foreign spill consumed the native reservation");
}
assert!(owner.ran.lock().unwrap().is_empty());
assert_eq!(owner.destroyed.load(Ordering::SeqCst),0);
for _ in 0..foreign+native {queue.dispatch_one();}
assert_eq!(*owner.ran.lock().unwrap(),(0..foreign+native).collect::<Vec<_>>());
assert_eq!(owner.destroyed.load(Ordering::SeqCst),foreign+native);
queue.request_quit();queue.dispatch_one();assert!(queue.retired_after_quit());
}
''')
        manifest = directory / 'Cargo.toml'
        manifest.write_text('[package]\nname="browser-runtime-integration"\nversion="0.1.0"\nedition="2024"\n'
            + '[workspace]\n[[bin]]\nname="browser-runtime-integration"\npath="browser-runtime.rs"\n'
            + '[features]\ntest-browser-smp=[]\n[dependencies]\naluminos-executor={path='
            + json.dumps(str(ROOT / 'services/executor')) + '}\n')
        for name, features in [('single', []), ('smp', ['test-browser-smp'])]:
            command = ['rustup', 'run', 'nightly-2026-10-26', 'cargo', 'run', '--offline',
                       '--manifest-path', str(manifest), '--target-dir', str(ROOT / 'target/host-fixtures')]
            if features:
                command += ['--features', ','.join(features)]
            execute(command, name + '-run')


if __name__ == '__main__':
    unittest.main()
