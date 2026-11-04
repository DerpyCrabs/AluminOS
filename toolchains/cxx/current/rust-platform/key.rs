// SPDX-License-Identifier: MIT
pub type Key = usize;
unsafe extern "C" {
    fn pthread_key_create(key: *mut Key, destructor: Option<unsafe extern "C" fn(*mut u8)>) -> i32;
    fn pthread_key_delete(key: Key) -> i32;
    fn pthread_setspecific(key: Key, value: *const u8) -> i32;
    fn pthread_getspecific(key: Key) -> *mut u8;
}
pub fn create(destructor: Option<unsafe extern "C" fn(*mut u8)>) -> Key {
    let mut key = 0;
    if unsafe { pthread_key_create(&mut key, destructor) } != 0 { rtabort!("AluminOS TLS key allocation failed"); }
    key
}
pub unsafe fn destroy(key: Key) {
    if unsafe { pthread_key_delete(key) } != 0 { rtabort!("AluminOS TLS key deletion failed"); }
}
pub unsafe fn set(key: Key, value: *mut u8) {
    if unsafe { pthread_setspecific(key, value) } != 0 { rtabort!("AluminOS TLS set failed"); }
}
#[allow(dead_code)]
pub unsafe fn get(key: Key) -> *mut u8 { unsafe { pthread_getspecific(key) } }
