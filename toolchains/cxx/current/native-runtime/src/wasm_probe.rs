// SPDX-License-Identifier: MIT
use libwasm_engine::runtime::{ExternValue, Store, Trap, Value};
use std::sync::Arc;

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_current_wasm_probe() -> u32 {
    let bytes = include_bytes!("../../LibWasm/Engine/tests/fixtures/basics.wasm");
    let Ok(module) = libwasm_engine::compile(bytes) else { return 30 };
    let mut store = Store::new();
    let Ok(instance) = store.instantiate(Arc::new(module), &[]) else { return 31 };
    let Some(ExternValue::Function(add)) = store.instance(instance).export("add") else { return 32 };
    if store.invoke(add, &[Value::I32(40), Value::I32(2)]).as_deref() != Ok(&[Value::I32(42)][..]) {
        return 33;
    }
    let Some(ExternValue::Function(out_of_bounds)) = store.instance(instance).export("out_of_bounds") else { return 34 };
    if store.invoke(out_of_bounds, &[]) != Err(Trap::MemoryOutOfBounds) {
        return 35;
    }
    let Some(ExternValue::Function(access)) = store.instance(instance).export("store_and_load") else { return 36 };
    if store.invoke(access, &[Value::I32(16), Value::I32(0x1234_5678)]).as_deref() != Ok(&[Value::I32(0x56)][..]) {
        return 37;
    }
    if store.invoke(access, &[Value::I32(65536), Value::I32(1)]) != Err(Trap::MemoryOutOfBounds) {
        return 38;
    }
    // Trapping must preserve the instance and leave it callable.
    if store.invoke(add, &[Value::I32(3), Value::I32(4)]).as_deref() != Ok(&[Value::I32(7)][..]) {
        return 39;
    }
    // (module (memory 1) (func (export "load") (param i32) (result i32)
    //   local.get 0 v128.load i32x4.extract_lane 0))
    // Keep this tiny fixture inline so qualification needs no guest filesystem.
    let simd = b"\0asm\x01\0\0\0\x01\x06\x01\x60\x01\x7f\x01\x7f\x03\x02\x01\0\x05\x03\x01\0\x01\x07\x08\x01\x04load\0\0\x0a\x0d\x01\x0b\0\x20\0\xfd\0\x04\0\xfd\x1b\0\x0b";
    let Ok(module) = libwasm_engine::compile(simd) else { return 40 };
    let Ok(instance) = store.instantiate(Arc::new(module), &[]) else { return 41 };
    let Some(ExternValue::Function(load)) = store.instance(instance).export("load") else { return 42 };
    for address in [0, 65520] {
        if store.invoke(load, &[Value::I32(address)]).as_deref() != Ok(&[Value::I32(0)][..]) { return 43; }
    }
    for address in [65521, 65536, -1] {
        if store.invoke(load, &[Value::I32(address)]) != Err(Trap::MemoryOutOfBounds) { return 44; }
    }
    0
}
