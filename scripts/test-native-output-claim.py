#!/usr/bin/env python3
"""Execute the production per-window/device output claim during recreation."""
from pathlib import Path
import subprocess
import tempfile
root=Path(__file__).resolve().parents[1]
s=(root/'kernel/src/native_application.rs').read_text()
code=s[s.index('#[derive(Default)]\nstruct ScreenClaim'):s.index('struct Screen {')]
disconnect=s[s.index('unsafe extern "C" fn disconnect('):s.index('unsafe extern "C" fn create_image(')]
code+='''
use core::ffi::c_void;
use std::{sync::Arc,cell::RefCell};
struct Screen {claim:RefCell<ScreenClaim>}
impl Screen {fn release(&self){self.claim.borrow_mut().release();}}
struct Consumer {context:*mut c_void,disconnect:unsafe extern "C" fn(*mut c_void)->i32}
struct Connection {inner:Consumer,screen:Arc<Screen>}
unsafe extern "C" fn result(p:*mut c_void)->i32 {unsafe{*p.cast::<i32>()}}
'''+disconnect
code+='''
#[test] fn quarantined_disconnect_preserves_connection_and_screen_claim() {
 let screen=Arc::new(Screen{claim:RefCell::new(ScreenClaim::default())});
 assert!(screen.claim.borrow_mut().acquire(1,2));let mut status=-4i32;
 let connection=Box::into_raw(Box::new(Connection{screen:screen.clone(),inner:Consumer{context:(&mut status as *mut i32).cast(),disconnect:result}})).cast();
 assert_eq!(unsafe{disconnect(connection)},-4);assert_eq!(screen.claim.borrow().users,1);assert_eq!(Arc::strong_count(&screen),2);
 status=0;assert_eq!(status,0);assert_eq!(unsafe{disconnect(connection)},0);
 assert_eq!(screen.claim.borrow().users,0);assert_eq!(Arc::strong_count(&screen),1);
}
#[test] fn recreating_chain_keeps_other_windows_and_devices_excluded() {
 let mut c=ScreenClaim::default();assert!(c.acquire(1,2));assert!(c.acquire(1,2));
 assert!(!c.acquire(3,2));assert!(!c.acquire(1,4));c.release();
 assert!(!c.acquire(3,2));assert_eq!(c.users,1);c.release();
 assert_eq!(c.users,0);assert!(c.acquire(3,4));c.release();
 assert!(!c.acquire(0,4));assert!(!c.acquire(3,0));
}
#[test] fn exhausted_reference_count_does_not_wrap() {
 let mut c=ScreenClaim{window:1,device:2,users:usize::MAX};assert!(!c.acquire(1,2));assert_eq!(c.users,usize::MAX);
}
'''
out=root/'target/native-output-tests';out.mkdir(parents=True,exist_ok=True)
with tempfile.TemporaryDirectory(dir=out) as d:
 p=Path(d);(p/'test.rs').write_text(code)
 subprocess.run(['rustc','--edition=2024','--test',str(p/'test.rs'),'-o',str(p/'test')],check=True)
 subprocess.run([str(p/'test')],check=True)
