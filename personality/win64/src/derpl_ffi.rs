macro_rules! bindings {
    ($name:ident) => {
        #[allow(
            dead_code,
            unused_imports,
            non_camel_case_types,
            non_snake_case,
            clippy::all
        )]
        pub mod $name {
            include!(concat!(
                env!("OUT_DIR"),
                "/win64_",
                stringify!($name),
                "_ffi.rs"
            ));
        }
    };
}

// Only the slice and callback adapters below may invoke descriptor-based APIs.
macro_rules! ffi_call {
    ($call:ident($($arg:expr),* $(,)?)) => {
        // SAFETY: Each descriptor borrows its buffer or callback for this synchronous
        // call. Mutable buffers are exclusive and no callback retains its context.
        unsafe { super::$call($($arg),*) }
    };
}

macro_rules! bindings_with_safe {
    ($name:ident, { $($body:tt)* }) => {
        #[allow(
            dead_code,
            unused_imports,
            non_camel_case_types,
            non_snake_case,
            clippy::all
        )]
        pub mod $name {
            include!(concat!(
                env!("OUT_DIR"),
                "/win64_",
                stringify!($name),
                "_ffi.rs"
            ));

            #[allow(dead_code, unused_imports, clippy::all)]
            pub mod safe {
                use super::*;
                $($body)*
            }
        }
    };
}

bindings!(abi_dispatch);
bindings!(process_sync);
bindings!(winsock_net);
bindings!(nsis_installer);
bindings!(runtime_core);
bindings!(api_tables);

bindings_with_safe!(audio_wasapi, {
    extern "C" fn submit_trampoline<F: FnMut(&[i16]) -> u32>(
        ctx: usize,
        samples: *const i16,
        len: usize,
    ) -> u32 {
        // SAFETY: ctx points to a live caller closure for the duration of the synchronous FFI call;
        // samples is valid for len i16 elements when len > 0.
        let (cb, slice) = unsafe {
            let cb = &mut *(ctx as *mut F);
            let slice = if len == 0 || samples.is_null() {
                &[][..]
            } else {
                core::slice::from_raw_parts(samples, len)
            };
            (cb, slice)
        };
        cb(slice)
    }


    pub fn wau_mix<F: FnMut(&[i16]) -> u32>(end: u64, frames: usize, submit: &mut F) -> u32 {
        ffi_call!(wau_mix(end, frames, core::ptr::from_mut(submit) as usize, Some(submit_trampoline::<F>)))
    }

    pub fn wau_pump<F: FnMut(&[i16]) -> u32>(clock: Clock, submit: &mut F) -> Reply {
        ffi_call!(wau_pump(clock, core::ptr::from_mut(submit) as usize, Some(submit_trampoline::<F>)))
    }
});

bindings_with_safe!(registry_store, {
    fn bytes_in(slice: &[u8]) -> WrgBytes {
        WrgBytes { ptr: slice.as_ptr(), len: slice.len() }
    }
    fn opt_bytes_in(slice: Option<&[u8]>) -> WrgBytes {
        match slice {
            Some(s) => WrgBytes { ptr: s.as_ptr(), len: s.len() },
            None => WrgBytes { ptr: core::ptr::null(), len: 0 },
        }
    }
    fn opt_out(slice: Option<&mut [u8]>) -> WrgOut {
        match slice {
            Some(s) => WrgOut { ptr: s.as_mut_ptr(), cap: s.len() },
            None => WrgOut { ptr: core::ptr::null_mut(), cap: 0 },
        }
    }
    pub fn wrg_new(profile: u32, split_views: bool, server: &[u8]) -> u64 { ffi_call!(wrg_new(profile, split_views, bytes_in(server))) }
    pub fn wrg_open_key(k: WrgKey, path: &[u8], access: u32) -> WrgOpen { ffi_call!(wrg_open_key(k, bytes_in(path), access)) }
    pub fn wrg_create_key(k: WrgKey, path: &[u8], class_name: &[u8], access: u32, now: u64) -> WrgOpen { ffi_call!(wrg_create_key(k, bytes_in(path), bytes_in(class_name), access, now)) }
    pub fn wrg_native_key(k: WrgKey, path: &[u8], access: u32, create: bool, now: u64) -> WrgOpen { ffi_call!(wrg_native_key(k, bytes_in(path), access, create, now)) }
    pub fn wrg_delete_key(k: WrgKey, path: &[u8], view: u32, reserved: u32, now: u64) -> u32 { ffi_call!(wrg_delete_key(k, bytes_in(path), view, reserved, now)) }
    pub fn wrg_delete_tree(k: WrgKey, path: Option<&[u8]>, now: u64) -> u32 { ffi_call!(wrg_delete_tree(k, opt_bytes_in(path), now)) }
    pub fn wrg_rename_key(k: WrgKey, path: &[u8], new_name: &[u8], now: u64) -> u32 { ffi_call!(wrg_rename_key(k, bytes_in(path), bytes_in(new_name), now)) }
    pub fn wrg_decode_name(raw: &[u8], wide: bool, out: Option<&mut [u8]>) -> WrgData { ffi_call!(wrg_decode_name(bytes_in(raw), wide, opt_out(out))) }
    pub fn wrg_set_value(k: WrgKey, name: &[u8], kind: u32, data: &[u8], wide: bool, now: u64) -> u32 { ffi_call!(wrg_set_value(k, bytes_in(name), kind, bytes_in(data), wide, now)) }
    pub fn wrg_delete_value(k: WrgKey, name: &[u8], now: u64) -> u32 { ffi_call!(wrg_delete_value(k, bytes_in(name), now)) }
    pub fn wrg_query_value(k: WrgKey, name: &[u8], wide: bool, out: Option<&mut [u8]>) -> WrgData { ffi_call!(wrg_query_value(k, bytes_in(name), wide, opt_out(out))) }
    pub fn wrg_get_value(k: WrgKey, path: &[u8], name: &[u8], flags: u32, wide: bool, out: Option<&mut [u8]>) -> WrgData { ffi_call!(wrg_get_value(k, bytes_in(path), bytes_in(name), flags, wide, opt_out(out))) }
    pub fn wrg_expand_env(id: u64, text: &[u8], out: Option<&mut [u8]>) -> WrgData { ffi_call!(wrg_expand_env(id, bytes_in(text), opt_out(out))) }
    pub fn wrg_enum_value(k: WrgKey, index: u32, wide: bool, name: Option<&mut [u8]>, data: Option<&mut [u8]>) -> WrgData { ffi_call!(wrg_enum_value(k, index, wide, opt_out(name), opt_out(data))) }
    pub fn wrg_enum_key(k: WrgKey, index: u32, wide: bool, name: Option<&mut [u8]>, cls: Option<&mut [u8]>) -> WrgInfo { ffi_call!(wrg_enum_key(k, index, wide, opt_out(name), opt_out(cls))) }
    pub fn wrg_query_info_key(k: WrgKey, wide: bool, cls: Option<&mut [u8]>) -> WrgInfo { ffi_call!(wrg_query_info_key(k, wide, opt_out(cls))) }
    pub fn wrg_snapshot(id: u64, out: Option<&mut [u8]>) -> WrgSnapshot { ffi_call!(wrg_snapshot(id, opt_out(out))) }
    pub fn wrg_restore(id: u64, bytes: &[u8], server: &[u8]) -> u32 { ffi_call!(wrg_restore(id, bytes_in(bytes), bytes_in(server))) }
    pub fn wrg_ensure_dns(id: u64, server: &[u8]) -> u32 { ffi_call!(wrg_ensure_dns(id, bytes_in(server))) }
});

bindings_with_safe!(vm_memory, {
    extern "C" fn noop_invoke(_: u64, _: u32, _: u64, _: u64, _: u64, _: u64, _: u64) -> u64 {
        0
    }
    extern "C" fn host_trampoline<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(
        ctx: u64,
        op: u32,
        a: u64,
        b: u64,
        c: u64,
        d: u64,
        e: u64,
    ) -> u64 {
        // SAFETY: ctx points to a live caller closure for the duration of this synchronous FFI call.
        let cb = unsafe { &mut *(ctx as usize as *mut F) };
        cb(op, a, b, c, d, e)
    }
    fn noop_host() -> Host {
        Host { ctx: 0, invoke: Some(noop_invoke) }
    }
    fn make_host<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(f: &mut F) -> Host {
        Host { ctx: core::ptr::from_mut(f) as usize as u64, invoke: Some(host_trampoline::<F>) }
    }
    #[derive(Clone, Copy, Default)]
    pub struct SafeSlabOps {
        pub generation: Option<extern "C" fn() -> u64>,
        pub register: Option<extern "C" fn(u64, u64) -> u64>,
        pub retire: Option<extern "C" fn(u64, u64) -> bool>,
        pub claim: Option<extern "C" fn(u64, u64, usize) -> u64>,
        pub release: Option<extern "C" fn(u64, u64) -> bool>,
        pub allocate: Option<extern "C" fn(u64, u64) -> SlotUpdate>,
        pub recycle: Option<extern "C" fn(u64, u64) -> bool>,
        pub free: Option<extern "C" fn(u64, u64) -> SlotUpdate>,
    }
    pub fn wvm_retire(epoch: u64) -> Reply {
        ffi_call!(wvm_retire(epoch, noop_host()))
    }
    pub fn wvm_retire_with<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(epoch: u64, h: &mut F) -> Reply {
        ffi_call!(wvm_retire(epoch, make_host(h)))
    }
    pub fn wvm_bind_slabs(epoch: u64, ops: SafeSlabOps) -> Reply {
        let raw = SlabOps {
            generation: ops.generation.map(|f| f as _),
            register: ops.register.map(|f| f as _),
            retire: ops.retire.map(|f| f as _),
            claim: ops.claim.map(|f| f as _),
            release: ops.release.map(|f| f as _),
            allocate: ops.allocate.map(|f| f as _),
            recycle: ops.recycle.map(|f| f as _),
            free: ops.free.map(|f| f as _),
        };
        ffi_call!(wvm_bind_slabs(epoch, raw))
    }
    pub fn wvm_reclaim<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(epoch: u64, h: &mut F) -> Reply { ffi_call!(wvm_reclaim(epoch, make_host(h))) }
    pub fn wvm_scrub<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(epoch: u64, h: &mut F) -> Reply { ffi_call!(wvm_scrub(epoch, make_host(h))) }
    pub fn wvm_virtual_alloc<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(epoch: u64, h: &mut F, address: u64, bytes: u64, flags: u32, prot: u32, cpu: u32) -> Reply { ffi_call!(wvm_virtual_alloc(epoch, make_host(h), address, bytes, flags, prot, cpu)) }
    pub fn wvm_virtual_free<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(epoch: u64, h: &mut F, address: u64, bytes: u64, flags: u32) -> Reply { ffi_call!(wvm_virtual_free(epoch, make_host(h), address, bytes, flags)) }
    pub fn wvm_virtual_protect<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(epoch: u64, h: &mut F, address: u64, bytes: u64, prot: u32) -> Reply { ffi_call!(wvm_virtual_protect(epoch, make_host(h), address, bytes, prot)) }
    pub fn wvm_fault<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(epoch: u64, h: &mut F, addr: u64, code: u32, guest: bool) -> Reply { ffi_call!(wvm_fault(epoch, make_host(h), addr, code, guest)) }
    pub fn wvm_prefault<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(epoch: u64, h: &mut F, addr: u64, bytes: u64) -> Reply { ffi_call!(wvm_prefault(epoch, make_host(h), addr, bytes)) }
    pub fn wvm_heap_alloc<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(epoch: u64, h: &mut F, n: u64, flags: u32, cpu: u32, teb: u64) -> Reply { ffi_call!(wvm_heap_alloc(epoch, make_host(h), n, flags, cpu, teb)) }
    pub fn wvm_heap_realloc<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(epoch: u64, h: &mut F, ptr: u64, n: u64, flags: u32, cpu: u32, teb: u64) -> Reply { ffi_call!(wvm_heap_realloc(epoch, make_host(h), ptr, n, flags, cpu, teb)) }
    pub fn wvm_heap_size<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(epoch: u64, h: &mut F, ptr: u64, len: u64) -> Reply { ffi_call!(wvm_heap_size(epoch, make_host(h), ptr, len)) }
    pub fn wvm_heap_free<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(epoch: u64, h: &mut F, ptr: u64, cpu: u32) -> Reply { ffi_call!(wvm_heap_free(epoch, make_host(h), ptr, cpu)) }
    pub fn wvm_create_file_mapping<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(epoch: u64, h: &mut F, spec: SectionSpec, name: &[u8], open: bool) -> Reply { ffi_call!(wvm_create_file_mapping(epoch, make_host(h), spec, name, open)) }
    pub fn wvm_close<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(epoch: u64, h: &mut F, id: u64) -> Reply { ffi_call!(wvm_close(epoch, make_host(h), id)) }
    pub fn wvm_map_view_of_file<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(epoch: u64, h: &mut F, id: u64, access: u32, off: u64, bytes: u64) -> Reply { ffi_call!(wvm_map_view_of_file(epoch, make_host(h), id, access, off, bytes)) }
    pub fn wvm_flush_view<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(epoch: u64, h: &mut F, addr: u64, bytes: u64) -> Reply { ffi_call!(wvm_flush_view(epoch, make_host(h), addr, bytes)) }
    pub fn wvm_unmap_view_of_file<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(epoch: u64, h: &mut F, addr: u64) -> Reply { ffi_call!(wvm_unmap_view_of_file(epoch, make_host(h), addr)) }
    pub fn wvm_flush_teb<F: FnMut(u32, u64, u64, u64, u64, u64) -> u64>(epoch: u64, h: &mut F, teb: u64) -> Reply { ffi_call!(wvm_flush_teb(epoch, make_host(h), teb)) }
});

bindings_with_safe!(pe_loader, {
    fn pe_in(slice: &[u8]) -> WpeIn {
        WpeIn { data: slice.as_ptr(), len: slice.len() }
    }
    fn pe_buf(slice: &mut [u8]) -> WpeBuf {
        WpeBuf { data: slice.as_mut_ptr(), cap: slice.len(), len: slice.len() }
    }
    pub fn wpe_parse(file: &[u8], out: &mut WpeInfo) -> u32 {  ffi_call!(wpe_parse(pe_in(file), out)) }
    pub fn wpe_section(file: &[u8], i: usize, out: &mut WpeSection) -> u32 {  ffi_call!(wpe_section(pe_in(file), i, out)) }
    pub fn wpe_directory(file: &[u8], i: usize, out: &mut WpeRange) -> u32 {  ffi_call!(wpe_directory(pe_in(file), i, out)) }
    pub fn wpe_resource(file: &[u8], kind: u16, id: u16, out: &mut WpeRange) -> u32 {  ffi_call!(wpe_resource(pe_in(file), kind, id, out)) }
    pub fn wpe_dependency(file: &[u8], i: usize, out: &mut [u8]) -> (u32, usize) { let mut _out_buf = pe_buf(out); let status = ffi_call!(wpe_dependency(pe_in(file), i, &mut _out_buf)); (status, _out_buf.len) }
    pub fn wpe_symbol(file: &[u8], i: usize, ordinal: &mut usize, rva: &mut usize, name: &mut [u8], target: &mut [u8]) -> (u32, usize, usize) { let mut _name_buf = pe_buf(name); let mut _target_buf = pe_buf(target); let status = ffi_call!(wpe_symbol(pe_in(file), i, ordinal, rva, &mut _name_buf, &mut _target_buf)); (status, _name_buf.len, _target_buf.len) }
    pub fn wpe_find(image: &[u8], dir: WpeRange, name: &[u8], ordinal: usize, rva: &mut usize) -> u32 {  ffi_call!(wpe_find(pe_in(image), dir, pe_in(name), ordinal, rva)) }
    pub fn wpe_tls_size(file: &[u8], size: &mut usize) -> u32 {  ffi_call!(wpe_tls_size(pe_in(file), size)) }
    pub fn wpe_tls(image: &[u8], dir: WpeRange, base: u64, out: &mut WpeTls) -> u32 {  ffi_call!(wpe_tls(pe_in(image), dir, base, out)) }
    pub fn wpe_relocate(image: &mut [u8], dir: WpeRange, delta: u64, count: &mut usize) -> u32 { let mut _image_buf = pe_buf(image); ffi_call!(wpe_relocate(&mut _image_buf, dir, delta, count)) }
    pub fn wpe_bound(file: &[u8], i: usize, out: &mut WpeBound) -> u32 {  ffi_call!(wpe_bound(pe_in(file), i, out)) }
    pub fn wpe_thunk(file: &[u8], image: &[u8], delay: bool, descriptor: bool, index: usize, out: &mut WpeThunk, count: &mut usize) -> u32 {  ffi_call!(wpe_thunk(pe_in(file), pe_in(image), delay, descriptor, index, out, count)) }
    pub fn wpe_patch(file: &[u8], image: &mut [u8], delay: bool, values: &[u8], count: &mut usize) -> u32 { let mut _image_buf = pe_buf(image); ffi_call!(wpe_patch(pe_in(file), &mut _image_buf, delay, pe_in(values), count)) }
    pub fn wpe_prepare(file: &[u8], base: u64, flags: u32, values: &[u8], image: &mut [u8], entry: &mut u64) -> u32 { let mut _image_buf = pe_buf(image); ffi_call!(wpe_prepare(pe_in(file), base, flags, pe_in(values), &mut _image_buf, entry)) }
    pub fn wpe_lookup(pdata: &[u8], rva: u32, f: &mut WpeFunction, index: &mut usize) -> u32 {  ffi_call!(wpe_lookup(pe_in(pdata), rva, f, index)) }
    pub fn wpe_unwind_info(image: &[u8], rva: u32, out: &mut WpeUnwind) -> u32 {  ffi_call!(wpe_unwind_info(pe_in(image), rva, out)) }
    pub fn wpe_code(image: &[u8], rva: u32, index: usize, out: &mut WpeCode) -> u32 {  ffi_call!(wpe_code(pe_in(image), rva, index, out)) }
    pub fn wpe_unwind(image: &[u8], base: u64, f: WpeFunction, context: &mut [u8], low: u64, stack: &[u8], slots: &mut [u8], step: &mut WpeStep) -> u32 { let mut _context_buf = pe_buf(context); let mut _slots_buf = pe_buf(slots); ffi_call!(wpe_unwind(pe_in(image), base, f, &mut _context_buf, low, pe_in(stack), &mut _slots_buf, step)) }
    pub fn wpe_walk(image: &[u8], base: u64, r: WpeRange, context: &mut [u8], low: u64, stack: &[u8]) -> u32 { let mut _context_buf = pe_buf(context); ffi_call!(wpe_walk(pe_in(image), base, r, &mut _context_buf, low, pe_in(stack))) }
    pub fn wpe_parent(frames: &[u8], rsp: u64, low: u64, high: u64, index: &mut usize) -> u32 {  ffi_call!(wpe_parent(pe_in(frames), rsp, low, high, index)) }
    pub fn wpe_exception(record: &mut [u8], pointers: &mut [u8], va: u64, ctx: u64, status: u32, flags: u32, pc: u64, info: &[u8]) -> u32 { let mut _record_buf = pe_buf(record); let mut _pointers_buf = pe_buf(pointers); ffi_call!(wpe_exception(&mut _record_buf, &mut _pointers_buf, va, ctx, status, flags, pc, pe_in(info))) }
    pub fn wpe_teb(out: &mut [u8], va: u64, peb_va: u64, top: u64, low: u64, pid: u64, tid: u64) -> u32 { let mut _out_buf = pe_buf(out); ffi_call!(wpe_teb(&mut _out_buf, va, peb_va, top, low, pid, tid)) }
    pub fn wpe_peb(out: &mut [u8], base: u64, cpus: u32) -> u32 { let mut _out_buf = pe_buf(out); ffi_call!(wpe_peb(&mut _out_buf, base, cpus)) }
    pub fn wpe_parameters(out: &mut [u8], va: u64, ldr: u64, heap: u64, path: u64, path_bytes: u16, line: u64, line_bytes: u16, env: u64) -> u32 { let mut _out_buf = pe_buf(out); ffi_call!(wpe_parameters(&mut _out_buf, va, ldr, heap, path, path_bytes, line, line_bytes, env)) }
    pub fn wpe_apartment(out: &mut [u8], op: u32) -> u32 { let mut _out_buf = pe_buf(out); ffi_call!(wpe_apartment(&mut _out_buf, op)) }
    pub fn wpe_attributes(out: &mut [u8], capacity: u32) -> u32 { let mut _out_buf = pe_buf(out); ffi_call!(wpe_attributes(&mut _out_buf, capacity)) }
    pub fn wpe_update(out: &mut [u8], kind: usize, size: usize, a: u64, b: u64) -> u32 { let mut _out_buf = pe_buf(out); ffi_call!(wpe_update(&mut _out_buf, kind, size, a, b)) }
    pub fn wpe_launch(attrs: &[u8], inherit: bool, array: &mut u64, count: &mut u32, restricted: &mut bool) -> u32 {  ffi_call!(wpe_launch(pe_in(attrs), inherit, array, count, restricted)) }
    pub fn wpe_job(attrs: &[u8], i: u64, addr: &mut u64) -> u32 {  ffi_call!(wpe_job(pe_in(attrs), i, addr)) }
    pub fn wpe_verify(wanted: &[u8], types: u32, conditions: u64, matches: &mut bool) -> u32 {  ffi_call!(wpe_verify(pe_in(wanted), types, conditions, matches)) }
    pub fn wpe_version(name: &[u8], out: &mut [u8]) -> (u32, usize) { let mut _out_buf = pe_buf(out); let status = ffi_call!(wpe_version(pe_in(name), &mut _out_buf)); (status, _out_buf.len) }
    pub fn wpe_query(bytes: &[u8], path: &[u8], out: &mut WpeValue) -> u32 {  ffi_call!(wpe_query(pe_in(bytes), pe_in(path), out)) }
    pub fn wpe_version_resource(bytes: &[u8], size: &mut usize) -> u32 {  ffi_call!(wpe_version_resource(pe_in(bytes), size)) }
    pub fn wpe_builtin(image: &mut [u8], base: u64) -> u32 { let mut _image_buf = pe_buf(image); ffi_call!(wpe_builtin(&mut _image_buf, base)) }
    pub fn wpe_builtin_handle(name: &[u8], base: u64, software: bool) -> u64 {  ffi_call!(wpe_builtin_handle(pe_in(name), base, software)) }
    pub fn wpe_builtin_name(addr: u64, base: u64, out: &mut [u8]) -> u32 { let mut _out_buf = pe_buf(out); ffi_call!(wpe_builtin_name(addr, base, &mut _out_buf)) }
    pub fn wpe_builtin_name_len(addr: u64, base: u64, out: &mut [u8]) -> (u32, usize) { let mut _out_buf = pe_buf(out); let status = ffi_call!(wpe_builtin_name(addr, base, &mut _out_buf)); (status, _out_buf.len) }
    pub fn wpe_fixed(name: &[u8], out: &mut WpeFixed) -> bool {  ffi_call!(wpe_fixed(pe_in(name), out)) }
    pub fn wpe_api(dll: &[u8], name: &[u8], kind: &mut usize, out: &mut [u8]) -> (u32, usize) { let mut _out_buf = pe_buf(out); let status = ffi_call!(wpe_api(pe_in(dll), pe_in(name), kind, &mut _out_buf)); (status, _out_buf.len) }
    pub fn wpe_native(dll: &[u8], name: &[u8], which: usize, num: u16, out: &mut [u8]) -> (u32, usize) { let mut _out_buf = pe_buf(out); let status = ffi_call!(wpe_native(pe_in(dll), pe_in(name), which, num, &mut _out_buf)); (status, _out_buf.len) }
    pub fn wpe_begin(id: u64, pid: u64, name: &[u8], caller: u64, flags: u32, addr: &mut u64) -> u32 {  ffi_call!(wpe_begin(id, pid, pe_in(name), caller, flags, addr)) }
    pub fn wpe_fail(id: u64, pid: u64, name: &[u8]) -> u32 {  ffi_call!(wpe_fail(id, pid, pe_in(name))) }
    pub fn wpe_stage(id: u64, pid: u64, name: &[u8], path: &[u8], file: &[u8], base: u64, caller: u64, main: bool, flags: u32, out: &mut [u8]) -> u32 { let mut _out_buf = pe_buf(out); ffi_call!(wpe_stage(id, pid, pe_in(name), pe_in(path), pe_in(file), base, caller, main, flags, &mut _out_buf)) }
    pub fn wpe_stage_len(id: u64, pid: u64, name: &[u8], path: &[u8], file: &[u8], base: u64, caller: u64, main: bool, flags: u32, out: &mut [u8]) -> (u32, usize) { let mut _out_buf = pe_buf(out); let status = ffi_call!(wpe_stage(id, pid, pe_in(name), pe_in(path), pe_in(file), base, caller, main, flags, &mut _out_buf)); (status, _out_buf.len) }
    pub fn wpe_enumerate(id: u64, pid: u64, index: usize, out: &mut WpeModule, path: &mut [u8]) -> u32 { let mut _path_buf = pe_buf(path); ffi_call!(wpe_enumerate(id, pid, index, out, &mut _path_buf)) }
    pub fn wpe_enumerate_len(id: u64, pid: u64, index: usize, out: &mut WpeModule, path: &mut [u8]) -> (u32, usize) { let mut _path_buf = pe_buf(path); let status = ffi_call!(wpe_enumerate(id, pid, index, out, &mut _path_buf)); (status, _path_buf.len) }
    pub fn wpe_handle(id: u64, pid: u64, name: &[u8], addr: u64, caller: u64, flags: u32, base: &mut u64) -> u32 {  ffi_call!(wpe_handle(id, pid, pe_in(name), addr, caller, flags, base)) }
    pub fn wpe_bind(id: u64, pid: u64, dll: &[u8], name: &[u8], num: usize, value: u64) -> u32 {  ffi_call!(wpe_bind(id, pid, pe_in(dll), pe_in(name), num, value)) }
    pub fn wpe_resolve(id: u64, pid: u64, caller: u64, dll: &[u8], name: &[u8], num: usize, addr: &mut u64) -> u32 {  ffi_call!(wpe_resolve(id, pid, caller, pe_in(dll), pe_in(name), num, addr)) }
    pub fn wpe_proc(id: u64, pid: u64, caller: u64, base: u64, name: &[u8], num: usize, addr: &mut u64) -> u32 {  ffi_call!(wpe_proc(id, pid, caller, base, pe_in(name), num, addr)) }
    pub fn wpe_delay(id: u64, pid: u64, caller: u64, file: &[u8], image: &mut [u8]) -> u32 { let mut _image_buf = pe_buf(image); ffi_call!(wpe_delay(id, pid, caller, pe_in(file), &mut _image_buf)) }
    pub fn wpe_tls_block(id: u64, pid: u64, base: u64, out: &mut [u8]) -> u32 { let mut _out_buf = pe_buf(out); ffi_call!(wpe_tls_block(id, pid, base, &mut _out_buf)) }
    pub fn wpe_tls_block_len(id: u64, pid: u64, base: u64, out: &mut [u8]) -> (u32, usize) { let mut _out_buf = pe_buf(out); let status = ffi_call!(wpe_tls_block(id, pid, base, &mut _out_buf)); (status, _out_buf.len) }
    pub fn wpe_gate(id: u64, base: u64, target: u64, text_start: u64, text_end: u64, image: &mut [u8], entry: &mut u64) -> u32 { let mut _image_buf = pe_buf(image); ffi_call!(wpe_gate(id, base, target, text_start, text_end, &mut _image_buf, entry)) }
    pub fn wpe_add_dir(id: u64, pid: u64, dir: &[u8], cwd: &[u8], cookie: &mut u64) -> u32 {  ffi_call!(wpe_add_dir(id, pid, pe_in(dir), pe_in(cwd), cookie)) }
    pub fn wpe_set_dir(id: u64, pid: u64, dir: &[u8], cwd: &[u8], reset: bool) -> u32 {  ffi_call!(wpe_set_dir(id, pid, pe_in(dir), pe_in(cwd), reset)) }
    pub fn wpe_get_dir(id: u64, pid: u64, out: &mut [u8]) -> u32 { let mut _out_buf = pe_buf(out); ffi_call!(wpe_get_dir(id, pid, &mut _out_buf)) }
    pub fn wpe_get_dir_len(id: u64, pid: u64, out: &mut [u8]) -> (u32, usize) { let mut _out_buf = pe_buf(out); let status = ffi_call!(wpe_get_dir(id, pid, &mut _out_buf)); (status, _out_buf.len) }
    pub fn wpe_scope(id: u64, pid: u64, name: &[u8], path: &[u8], exe: &[u8]) -> u32 {  ffi_call!(wpe_scope(id, pid, pe_in(name), pe_in(path), pe_in(exe))) }
    pub fn wpe_search(id: u64, pid: u64, name: &[u8], exe: &[u8], cwd: &[u8], path: &[u8], flags: u32, out: &mut [u8]) -> u32 { let mut _out_buf = pe_buf(out); ffi_call!(wpe_search(id, pid, pe_in(name), pe_in(exe), pe_in(cwd), pe_in(path), flags, &mut _out_buf)) }
    pub fn wpe_search_len(id: u64, pid: u64, name: &[u8], exe: &[u8], cwd: &[u8], path: &[u8], flags: u32, out: &mut [u8]) -> (u32, usize) { let mut _out_buf = pe_buf(out); let status = ffi_call!(wpe_search(id, pid, pe_in(name), pe_in(exe), pe_in(cwd), pe_in(path), flags, &mut _out_buf)); (status, _out_buf.len) }
    pub fn wpe_protections(file: &[u8], base: u64, out: &mut [u8], alignment: &mut usize) -> u32 { let mut _out_buf = pe_buf(out); ffi_call!(wpe_protections(pe_in(file), base, &mut _out_buf, alignment)) }
    pub fn wpe_protections_len(file: &[u8], base: u64, out: &mut [u8], alignment: &mut usize) -> (u32, usize) { let mut _out_buf = pe_buf(out); let status = ffi_call!(wpe_protections(pe_in(file), base, &mut _out_buf, alignment)); (status, _out_buf.len) }
    pub fn wpe_preload(file: &[u8], flags: u32, software: bool, out: &mut [u8]) -> u32 { let mut _out_buf = pe_buf(out); ffi_call!(wpe_preload(pe_in(file), flags, software, &mut _out_buf)) }
    pub fn wpe_preload_len(file: &[u8], flags: u32, software: bool, out: &mut [u8]) -> (u32, usize) { let mut _out_buf = pe_buf(out); let status = ffi_call!(wpe_preload(pe_in(file), flags, software, &mut _out_buf)); (status, _out_buf.len) }
    pub fn wpe_bound_target(id: u64, pid: u64, caller: u64, file: &[u8], index: usize, va: u64, out: &mut u64) -> u32 {  ffi_call!(wpe_bound_target(id, pid, caller, pe_in(file), index, va, out)) }
    pub fn wpe_scope_next(image: &[u8], rva: u32, pc: usize, target: usize, cleanup: bool, cursor: &mut usize, out: &mut WpeScope) -> u32 {  ffi_call!(wpe_scope_next(pe_in(image), rva, pc, target, cleanup, cursor, out)) }
    pub fn wpe_command_line(args: &[u8], out: &mut [u8]) -> u32 { let mut _out_buf = pe_buf(out); ffi_call!(wpe_command_line(pe_in(args), &mut _out_buf)) }
    pub fn wpe_command_line_len(args: &[u8], out: &mut [u8]) -> (u32, usize) { let mut _out_buf = pe_buf(out); let status = ffi_call!(wpe_command_line(pe_in(args), &mut _out_buf)); (status, _out_buf.len) }
    pub fn wpe_ldr(out: &mut [u8], va: u64, links: &[u8]) -> u32 { let mut _out_buf = pe_buf(out); ffi_call!(wpe_ldr(&mut _out_buf, va, pe_in(links))) }
    pub fn wpe_dll_info(file: &[u8], name: &mut [u8], ordinal_base: &mut usize, entries: &mut usize) -> (u32, usize) { let mut _name_buf = pe_buf(name); let status = ffi_call!(wpe_dll_info(pe_in(file), &mut _name_buf, ordinal_base, entries)); (status, _name_buf.len) }
});

bindings_with_safe!(window_desktop, {
    fn wd_text(slice: &[u8]) -> Text {
        Text { ptr: slice.as_ptr(), len: slice.len() }
    }
    fn wd_buf(slice: &mut [u8]) -> Buffer {
        Buffer { ptr: slice.as_mut_ptr(), len: slice.len() }
    }
    pub fn wwd_register_class(pid: u32, tid: u64, name: &[u8], info: ClassInfo, error: &mut u32) -> u16 { ffi_call!(wwd_register_class(pid, tid, wd_text(name), info, error)) }
    pub fn wwd_class_info(pid: u32, atom: u16, name: &[u8]) -> ClassInfo { ffi_call!(wwd_class_info(pid, atom, wd_text(name))) }
    pub fn wwd_unregister_class(pid: u32, atom: u16, name: &[u8]) -> u32 { ffi_call!(wwd_unregister_class(pid, atom, wd_text(name))) }
    pub fn wwd_create_window(c: Create, name: &[u8], title: &[u8]) -> u64 { ffi_call!(wwd_create_window(c, wd_text(name), wd_text(title))) }
    pub fn wwd_find_window(parent: u64, after: u64, atom: u16, name: &[u8], title: &[u8], match_title: bool) -> u64 { ffi_call!(wwd_find_window(parent, after, atom, wd_text(name), wd_text(title), match_title)) }
    pub fn wwd_window_text(h: u64, class_name: bool, dst: &mut [u8]) -> usize { ffi_call!(wwd_window_text(h, class_name, wd_buf(dst))) }
    pub fn wwd_set_title(h: u64, title: &[u8]) -> bool { ffi_call!(wwd_set_title(h, wd_text(title))) }
    pub fn wwd_register_message(name: &[u8]) -> u32 { ffi_call!(wwd_register_message(wd_text(name))) }
    pub fn wwd_get_raw_input_data(pid: u32, h: u64, cmd: u32, header: u32, buf: &mut [u8], needed: &mut u32) -> u32 { ffi_call!(wwd_get_raw_input_data(pid, h, cmd, header, wd_buf(buf), needed)) }
    pub fn wwd_get_raw_input_buffer(tid: u64, header: u32, buf: &mut [u8], bytes: &mut u32, error: &mut u32) -> u32 { ffi_call!(wwd_get_raw_input_buffer(tid, header, wd_buf(buf), bytes, error)) }
    pub fn wwd_get_prop(h: u64, key: &[u8]) -> u64 { ffi_call!(wwd_get_prop(h, wd_text(key))) }
    pub fn wwd_set_prop(h: u64, key: &[u8], value: u64) -> bool { ffi_call!(wwd_set_prop(h, wd_text(key), value)) }
    pub fn wwd_remove_prop(h: u64, key: &[u8]) -> u64 { ffi_call!(wwd_remove_prop(h, wd_text(key))) }
    pub fn wwd_register_clipboard_format(name: &[u8]) -> u32 { ffi_call!(wwd_register_clipboard_format(wd_text(name))) }
    pub fn wwd_enum_display_settings_w(index: u32, buf: &mut [u8], extended: bool) -> bool { ffi_call!(wwd_enum_display_settings_w(index, wd_buf(buf), extended)) }
    pub fn wwd_get_monitor_info(tid: u64, monitor: u64, wide: bool, buf: &mut [u8]) -> u32 { ffi_call!(wwd_get_monitor_info(tid, monitor, wide, wd_buf(buf))) }
    pub fn wwd_pointer_info(tid: u64, id: u32, buf: &mut [u8]) -> u32 { ffi_call!(wwd_pointer_info(tid, id, wd_buf(buf))) }
    pub fn wwd_enum_windows(parent: u64, tid: u64, buf: &mut [u8]) -> usize { ffi_call!(wwd_enum_windows(parent, tid, wd_buf(buf))) }
    pub fn wwd_known_folder_path(id: u32, buf: &mut [u8]) -> usize { ffi_call!(wwd_known_folder_path(id, wd_buf(buf))) }
    pub fn wwd_special_folder_path(id: u32, wide: bool, buf: &mut [u8]) -> usize { ffi_call!(wwd_special_folder_path(id, wide, wd_buf(buf))) }
    pub fn wwd_raw_device_info(dev: u64, cmd: u32, wide: bool, buf: &mut [u8], needed: &mut u32) -> u32 { ffi_call!(wwd_raw_device_info(dev, cmd, wide, wd_buf(buf), needed)) }
    pub fn wwd_raw_device_list(cb: u32, buf: &mut [u8], count: &mut u32) -> u32 { ffi_call!(wwd_raw_device_list(cb, wd_buf(buf), count)) }
    pub fn wwd_enum_display_devices_w(named: bool, index: u32, buf: &mut [u8]) -> bool { ffi_call!(wwd_enum_display_devices_w(named, index, wd_buf(buf))) }
    pub fn wwd_key_name_w(lp: u32, buf: &mut [u8]) -> usize { ffi_call!(wwd_key_name_w(lp, wd_buf(buf))) }
    pub fn wwd_user_object_descriptor(h: u64, fields: u32, buf: &mut [u8], needed: &mut usize) -> u32 { ffi_call!(wwd_user_object_descriptor(h, fields, wd_buf(buf), needed)) }
    pub fn wwd_variant_copy(src: &[u8], buf: &mut [u8], change: bool, vt: u16) -> u32 { ffi_call!(wwd_variant_copy(wd_text(src), wd_buf(buf), change, vt)) }
    pub fn wwd_keyboard_layout_name(wide: bool, buf: &mut [u8]) -> usize { ffi_call!(wwd_keyboard_layout_name(wide, wd_buf(buf))) }
    pub fn wwd_get_keyboard_state(buf: &mut [u8]) -> bool { ffi_call!(wwd_get_keyboard_state(wd_buf(buf))) }
    pub fn wwd_system_parameters_info(tid: u64, action: u32, buf: &mut [u8]) -> bool { ffi_call!(wwd_system_parameters_info(tid, action, wd_buf(buf))) }
    pub fn wwd_class_record(info: ClassInfo, name: u64, extended: bool, buf: &mut [u8]) -> u32 { ffi_call!(wwd_class_record(info, name, extended, wd_buf(buf))) }
    pub fn wwd_get_window_info(tid: u64, h: u64, buf: &mut [u8]) -> bool { ffi_call!(wwd_get_window_info(tid, h, wd_buf(buf))) }
    pub fn wwd_get_window_placement(buf: &mut [u8]) -> bool { ffi_call!(wwd_get_window_placement(wd_buf(buf))) }
    pub fn wwd_get_cursor_info(buf: &mut [u8]) -> bool { ffi_call!(wwd_get_cursor_info(wd_buf(buf))) }
    pub fn wwd_object_name_hash(name: &[u8], desktop: bool, station: u64, hash: &mut u64) -> u32 { ffi_call!(wwd_object_name_hash(wd_text(name), desktop, station, hash)) }
    pub fn wwd_service_station_name(pid: u32, h: u64, buf: &mut [u8]) -> usize { ffi_call!(wwd_service_station_name(pid, h, wd_buf(buf))) }
    pub fn wwd_object_commit(id: u64, name: &[u8], acl: &[u8]) -> u32 { ffi_call!(wwd_object_commit(id, wd_text(name), wd_text(acl))) }
    pub fn wwd_object_name(h: u64, id: u64, buf: &mut [u8]) -> usize { ffi_call!(wwd_object_name(h, id, wd_buf(buf))) }
    pub fn wwd_object_security(id: u64, rights: u32, fields: u32, buf: &mut [u8], needed: &mut usize) -> u32 { ffi_call!(wwd_object_security(id, rights, fields, wd_buf(buf), needed)) }
    pub fn wwd_set_object_security(h: u64, id: u64, rights: u32, owner: &[u8], acl: &[u8], set_acl: bool) -> u32 { ffi_call!(wwd_set_object_security(h, id, rights, wd_text(owner), wd_text(acl), set_acl)) }
    pub fn wwd_get_last_input_info(now: u64, buf: &mut [u8]) -> u32 { ffi_call!(wwd_get_last_input_info(now, wd_buf(buf))) }
    pub fn wwd_key_name_a(lp: u32, buf: &mut [u8]) -> usize { ffi_call!(wwd_key_name_a(lp, wd_buf(buf))) }
    pub fn wwd_decode_text(src: &[u8], wide: bool, buf: &mut [u8]) -> usize { ffi_call!(wwd_decode_text(wd_text(src), wide, wd_buf(buf))) }
    pub fn wwd_encode_text(src: &[u8], wide: bool, buf: &mut [u8]) -> usize { ffi_call!(wwd_encode_text(wd_text(src), wide, wd_buf(buf))) }
    pub fn wwd_register_class_record(pid: u32, tid: u64, record: &[u8], extended: bool, name: &[u8], wide: bool, error: &mut u32) -> u16 { ffi_call!(wwd_register_class_record(pid, tid, wd_text(record), extended, wd_text(name), wide, error)) }
    pub fn wwd_create_struct(c: Create, param: u64, instance: u64, title: u64, class_arg: u64, buf: &mut [u8]) -> bool { ffi_call!(wwd_create_struct(c, param, instance, title, class_arg, wd_buf(buf))) }
    pub fn wwd_register_raw_input_devices(pid: u32, records: &[u8], count: u32, stride: u32) -> bool { ffi_call!(wwd_register_raw_input_devices(pid, wd_text(records), count, stride)) }
    pub fn wwd_window_text_w(h: u64, class_name: bool, dst: &mut [u8], error: &mut u32) -> usize { ffi_call!(wwd_window_text_w(h, class_name, wd_buf(dst), error)) }
});

bindings_with_safe!(fs_sysinfo, {
    fn fs_in(slice: &[u8]) -> WfsBytes {
        WfsBytes { ptr: slice.as_ptr(), len: slice.len() }
    }
    fn fs_out(slice: &mut [u8]) -> WfsOutput {
        WfsOutput { ptr: slice.as_mut_ptr(), len: slice.len() }
    }
    pub fn wfs_normalize(raw: &[u8], cwd: &[u8], out: &mut [u8]) -> WfsResult { ffi_call!(wfs_normalize(fs_in(raw), fs_in(cwd), fs_out(out))) }
    pub fn wfs_lock_key(raw: &[u8], out: &mut [u8]) -> WfsResult { ffi_call!(wfs_lock_key(fs_in(raw), fs_out(out))) }
    pub fn wfs_start(pid: u32, cwd: &[u8], cmd: &[u8], env: &[u8], defaults: bool) -> WfsResult { ffi_call!(wfs_start(pid, fs_in(cwd), fs_in(cmd), fs_in(env), defaults)) }
    pub fn wfs_set_current_dir(pid: u32, path: &[u8]) -> WfsResult { ffi_call!(wfs_set_current_dir(pid, fs_in(path))) }
    pub fn wfs_current_dir(pid: u32, wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_current_dir(pid, wide, fs_out(out))) }
    pub fn wfs_resolve(pid: u32, path: &[u8], out: &mut [u8]) -> WfsResult { ffi_call!(wfs_resolve(pid, fs_in(path), fs_out(out))) }
    pub fn wfs_full_path(pid: u32, path: &[u8], wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_full_path(pid, fs_in(path), wide, fs_out(out))) }
    pub fn wfs_search_candidate(pid: u32, dirs: &[u8], name: &[u8], ext: &[u8], index: usize, wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_search_candidate(pid, fs_in(dirs), fs_in(name), fs_in(ext), index, wide, fs_out(out))) }
    pub fn wfs_temp_file(pid: u32, dir: &[u8], prefix: &[u8], unique: u32, wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_temp_file(pid, fs_in(dir), fs_in(prefix), unique, wide, fs_out(out))) }
    pub fn wfs_set_variable(pid: u32, key: &[u8], value: &[u8], remove: bool) -> WfsResult { ffi_call!(wfs_set_variable(pid, fs_in(key), fs_in(value), remove)) }
    pub fn wfs_get_variable(pid: u32, key: &[u8], wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_get_variable(pid, fs_in(key), wide, fs_out(out))) }
    pub fn wfs_expand(pid: u32, src: &[u8], wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_expand(pid, fs_in(src), wide, fs_out(out))) }
    pub fn wfs_environment(pid: u32, wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_environment(pid, wide, fs_out(out))) }
    pub fn wfs_set_environment(pid: u32, block: &[u8], wide: bool) -> WfsResult { ffi_call!(wfs_set_environment(pid, fs_in(block), wide)) }
    pub fn wfs_command_line(pid: u32, wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_command_line(pid, wide, fs_out(out))) }
    pub fn wfs_quote_args(args: &[u8], wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_quote_args(fs_in(args), wide, fs_out(out))) }
    pub fn wfs_dll_change(pid: u32, cookie: u64, path: &[u8], remove: bool) -> WfsResult { ffi_call!(wfs_dll_change(pid, cookie, fs_in(path), remove)) }
    pub fn wfs_dll_dirs(pid: u32, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_dll_dirs(pid, fs_out(out))) }
    pub fn wfs_times(pid: u32, now: u64, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_times(pid, now, fs_out(out))) }
    pub fn wfs_stdout(pid: u32, h: u64, bytes: &[u8], now: u64, profile: &[u8]) -> WfsResult { ffi_call!(wfs_stdout(pid, h, fs_in(bytes), now, fs_in(profile))) }
    pub fn wfs_flush_stdout(pid: u32, partial: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_flush_stdout(pid, partial, fs_out(out))) }
    pub fn wfs_canonical(path: &[u8], shell: bool, wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_canonical(fs_in(path), shell, wide, fs_out(out))) }
    pub fn wfs_combine(base: &[u8], tail: &[u8], wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_combine(fs_in(base), fs_in(tail), wide, fs_out(out))) }
    pub fn wfs_skip_root(path: &[u8], wide: bool) -> WfsResult { ffi_call!(wfs_skip_root(fs_in(path), wide)) }
    pub fn wfs_remove_spec(path: &[u8], wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_remove_spec(fs_in(path), wide, fs_out(out))) }
    pub fn wfs_append_path(base: &[u8], more: &[u8], wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_append_path(fs_in(base), fs_in(more), wide, fs_out(out))) }
    pub fn wfs_encode(text: &[u8], wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_encode(fs_in(text), wide, fs_out(out))) }
    pub fn wfs_decode(data: &[u8], strict: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_decode(fs_in(data), strict, fs_out(out))) }
    pub fn wfs_device(path: &[u8], access: u32) -> WfsResult { ffi_call!(wfs_device(fs_in(path), access)) }
    pub fn wfs_match(pattern: &[u8], name: &[u8]) -> WfsResult { ffi_call!(wfs_match(fs_in(pattern), fs_in(name))) }
    pub fn wfs_lookup_component(name: &[u8], listing: &[u8], out: &mut [u8]) -> WfsResult { ffi_call!(wfs_lookup_component(fs_in(name), fs_in(listing), fs_out(out))) }
    pub fn wfs_open_plan(pid: u32, path: &[u8], opts: WfsOpen, exists: bool) -> WfsResult { ffi_call!(wfs_open_plan(pid, fs_in(path), opts, exists)) }
    pub fn wfs_open(pid: u32, path: &[u8], opts: WfsOpen, exists: bool, meta: WfsMeta) -> WfsResult { ffi_call!(wfs_open(pid, fs_in(path), opts, exists, meta)) }
    pub fn wfs_evict(path: &[u8]) -> WfsResult { ffi_call!(wfs_evict(fs_in(path))) }
    pub fn wfs_file_path(pid: u32, h: u64, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_file_path(pid, h, fs_out(out))) }
    pub fn wfs_final_path(pid: u32, h: u64, flags: u32, wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_final_path(pid, h, flags, wide, fs_out(out))) }
    pub fn wfs_ram_write(pid: u32, h: u64, explicit: bool, offset: u64, data: &[u8]) -> WfsResult { ffi_call!(wfs_ram_write(pid, h, explicit, offset, fs_in(data))) }
    pub fn wfs_ram_read(pid: u32, h: u64, explicit: bool, offset: u64, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_ram_read(pid, h, explicit, offset, fs_out(out))) }
    pub fn wfs_file_info(pid: u32, h: u64, class: u32, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_file_info(pid, h, class, fs_out(out))) }
    pub fn wfs_attributes(meta: WfsMeta, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_attributes(meta, fs_out(out))) }
    pub fn wfs_set_info(pid: u32, h: u64, class: u32, data: &[u8]) -> WfsResult { ffi_call!(wfs_set_info(pid, h, class, fs_in(data))) }
    pub fn wfs_rename_plan(pid: u32, h: u64, data: &[u8], ex: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_rename_plan(pid, h, fs_in(data), ex, fs_out(out))) }
    pub fn wfs_renamed(pid: u32, h: u64, path: &[u8]) -> WfsResult { ffi_call!(wfs_renamed(pid, h, fs_in(path))) }
    pub fn wfs_system_info(machine: WfsMachine, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_system_info(machine, fs_out(out))) }
    pub fn wfs_memory_status(machine: WfsMachine, extended: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_memory_status(machine, extended, fs_out(out))) }
    pub fn wfs_process_memory(machine: WfsMachine, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_process_memory(machine, fs_out(out))) }
    pub fn wfs_performance_info(machine: WfsMachine, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_performance_info(machine, fs_out(out))) }
    pub fn wfs_nt_query_system(machine: WfsMachine, class: u32, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_nt_query_system(machine, class, fs_out(out))) }
    pub fn wfs_logical_processors(cpus: u32, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_logical_processors(cpus, fs_out(out))) }
    pub fn wfs_logical_processors_ex(cpus: u32, relation: u32, ranks: &[u8], out: &mut [u8]) -> WfsResult { ffi_call!(wfs_logical_processors_ex(cpus, relation, fs_in(ranks), fs_out(out))) }
    pub fn wfs_cpu_sets(cpus: u32, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_cpu_sets(cpus, fs_out(out))) }
    pub fn wfs_group_affinity(cpus: u32, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_group_affinity(cpus, fs_out(out))) }
    pub fn wfs_system_time(ft: u64, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_system_time(ft, fs_out(out))) }
    pub fn wfs_time_zone(dynamic: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_time_zone(dynamic, fs_out(out))) }
    pub fn wfs_local_time(data: &[u8], out: &mut [u8]) -> WfsResult { ffi_call!(wfs_local_time(fs_in(data), fs_out(out))) }
    pub fn wfs_date_format(t: WfsTime, pattern: &[u8], clock: bool, wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_date_format(t, fs_in(pattern), clock, wide, fs_out(out))) }
    pub fn wfs_version_ex(wide: bool, size: usize, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_version_ex(wide, size, fs_out(out))) }
    pub fn wfs_verify_version(data: &[u8], wide: bool, types: u32, conditions: u64) -> WfsResult { ffi_call!(wfs_verify_version(fs_in(data), wide, types, conditions)) }
    pub fn wfs_startup_info(out: &mut [u8]) -> WfsResult { ffi_call!(wfs_startup_info(fs_out(out))) }
    pub fn wfs_power_status(out: &mut [u8]) -> WfsResult { ffi_call!(wfs_power_status(fs_out(out))) }
    pub fn wfs_power_scheme(out: &mut [u8]) -> WfsResult { ffi_call!(wfs_power_scheme(fs_out(out))) }
    pub fn wfs_power_name(out: &mut [u8]) -> WfsResult { ffi_call!(wfs_power_name(fs_out(out))) }
    pub fn wfs_user_name(wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_user_name(wide, fs_out(out))) }
    pub fn wfs_computer_name(wide: bool, extended: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_computer_name(wide, extended, fs_out(out))) }
    pub fn wfs_user_profile(wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_user_profile(wide, fs_out(out))) }
    pub fn wfs_known_folder(id: u32, guid: bool, wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_known_folder(id, guid, wide, fs_out(out))) }
    pub fn wfs_windows_directory(wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_windows_directory(wide, fs_out(out))) }
    pub fn wfs_system_directory(wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_system_directory(wide, fs_out(out))) }
    pub fn wfs_temp_path(wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_temp_path(wide, fs_out(out))) }
    pub fn wfs_volume_path(wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_volume_path(wide, fs_out(out))) }
    pub fn wfs_drives(wide: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_drives(wide, fs_out(out))) }
    pub fn wfs_drive_type(path: &[u8], wide: bool) -> WfsResult { ffi_call!(wfs_drive_type(fs_in(path), wide)) }
    pub fn wfs_volume_info(wide: bool, label: &mut [u8], fs: &mut [u8]) -> WfsResult { ffi_call!(wfs_volume_info(wide, fs_out(label), fs_out(fs))) }
    pub fn wfs_disk_space(total: u64, free_bytes: u64, extended: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_disk_space(total, free_bytes, extended, fs_out(out))) }
    pub fn wfs_console_title(out: &mut [u8]) -> WfsResult { ffi_call!(wfs_console_title(fs_out(out))) }
    pub fn wfs_console_info(h: u64, cursor: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_console_info(h, cursor, fs_out(out))) }
    pub fn wfs_scan_open(pid: u32, id: u64, owner: u64, dir: &[u8], pattern: &[u8]) -> WfsResult { ffi_call!(wfs_scan_open(pid, id, owner, fs_in(dir), fs_in(pattern))) }
    pub fn wfs_scan_add(pid: u32, id: u64, name: &[u8], meta: WfsMeta) -> WfsResult { ffi_call!(wfs_scan_add(pid, id, fs_in(name), meta)) }
    pub fn wfs_scan_next(pid: u32, id: u64, index: usize, wide: bool, first: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_scan_next(pid, id, index, wide, first, fs_out(out))) }
    pub fn wfs_watch(pid: u32, req: WfsWatch, path: &[u8]) -> WfsResult { ffi_call!(wfs_watch(pid, req, fs_in(path))) }
    pub fn wfs_notify(path: &[u8], action: u32, filter: u32) -> WfsResult { ffi_call!(wfs_notify(fs_in(path), action, filter)) }
    pub fn wfs_poll(pid: u32, h: u64, over: u64, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_poll(pid, h, over, fs_out(out))) }
    pub fn wfs_change_record(action: u32, name: &[u8], out: &mut [u8]) -> WfsResult { ffi_call!(wfs_change_record(action, fs_in(name), fs_out(out))) }
    pub fn wfs_pipe_read(pid: u32, h: u64, peek: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_pipe_read(pid, h, peek, fs_out(out))) }
    pub fn wfs_pipe_write(pid: u32, h: u64, data: &[u8]) -> WfsResult { ffi_call!(wfs_pipe_write(pid, h, fs_in(data))) }
    pub fn wfs_format_message(wide: bool, flags: u32, id: u32, size: u32, template: &[u8], words: &[u8], strings: &[u8], out: &mut [u8]) -> WfsResult { ffi_call!(wfs_format_message(wide, flags, id, size, fs_in(template), fs_in(words), fs_in(strings), fs_out(out))) }
    pub fn wfs_io_status(write: bool, requested: u32, bytes: u32, error: u32, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_io_status(write, requested, bytes, error, fs_out(out))) }
    pub fn wfs_take_io(pid: u32, tid: u32, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_take_io(pid, tid, fs_out(out))) }
    pub fn wfs_io_counters(out: &mut [u8]) -> WfsResult { ffi_call!(wfs_io_counters(fs_out(out))) }
    pub fn wfs_stack_limits(teb: &[u8]) -> WfsResult { ffi_call!(wfs_stack_limits(fs_in(teb))) }
    pub fn wfs_mutation_plan(op: u32, src: &[u8], dst: &[u8], exists: bool, overwrite: bool) -> WfsResult { ffi_call!(wfs_mutation_plan(op, fs_in(src), fs_in(dst), exists, overwrite)) }
    pub fn wfs_mutation_done(op: u32, src: &[u8], dst: &[u8], directory: bool, error: u32) -> WfsResult { ffi_call!(wfs_mutation_done(op, fs_in(src), fs_in(dst), directory, error)) }
    pub fn wfs_scan_batch(pid: u32, id: u64, index: usize, first: bool, class: u32, single: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_scan_batch(pid, id, index, first, class, single, fs_out(out))) }
    pub fn wfs_nt_entry(name: &[u8], meta: WfsMeta, class: u32, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_nt_entry(fs_in(name), meta, class, fs_out(out))) }
    pub fn wfs_hosts_file(content: bool, out: &mut [u8]) -> WfsResult { ffi_call!(wfs_hosts_file(content, fs_out(out))) }
    pub fn wfs_wide_length(data: &[u8]) -> WfsResult { ffi_call!(wfs_wide_length(fs_in(data))) }
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_api_set_resolves_to_advapi32() {
        let mut name = [0; 16];
        let len = abi_dispatch::wabi_canonical_dll(
            b"dir/API-MS-WIN-CORE-LOCALREGISTRY-l1.dll",
            &mut name,
        );
        assert_eq!(&name[..len], b"advapi32");
    }

    #[test]
    fn builtin_address_round_trips_through_guest_base() {
        let address = 0x7fff_0001_1234;
        let base = 0x7000_0000;
        let guest = pe_loader::wpe_logical(address, base, true);
        assert_eq!(guest, base + 0x1234);
        assert_eq!(pe_loader::wpe_logical(guest, base, false), address);
    }

    #[test]
    fn view_covers_remaining_bytes_and_rounds_to_pages() {
        let view = vm_memory::wvm_view_range(0x11001, 0x10000, 0);
        assert_eq!((view.error, view.value, view.extra), (0, 4097, 8192));
        assert_eq!(vm_memory::wvm_view_range(0x11001, 1, 0).error, 1132);
    }

    #[test]
    fn auto_reset_event_satisfies_one_wait() {
        use process_sync::*;
        const PID: u32 = 0x7f00_0001;
        const TID: u64 = 0x7f00_0002;
        assert_eq!(wps_process_create(PID, 0, false).value, u64::from(PID));
        let event = wps_sync_create(PID, 1, 0, 1, 3, false, 0x1000_0000, 0, b"", false);
        assert_eq!(event.error, 0);
        let wait = || wps_wait(PID, TID, &[event.value], false, 0, 0);
        assert_eq!(wait().value, 0);
        assert_eq!(wait().value, 258);
        let _ = wps_process_exit(PID, 0);
        let _ = wps_reap(PID);
    }

    #[test]
    fn filetime_preserves_hundred_nanosecond_ticks() {
        let ticks = fs_sysinfo::wfs_unix_filetime(0, 1234);
        assert_eq!(ticks.value, 116_444_736_000_000_012);
        let unix = fs_sysinfo::wfs_filetime_unix(ticks.value);
        assert_eq!((unix.value, unix.aux), (0, 1200));
    }

    #[test]
    fn ipv4_address_uses_network_byte_order() {
        let mut octets = [0; 4];
        let result = winsock_net::wws_inet_pton(2, b"192.0.2.1", &mut octets);
        assert_eq!((result.error, result.value), (0, 1));
        assert_eq!(octets, [192, 0, 2, 1]);
    }

    #[test]
    fn message_queue_belongs_to_one_process() {
        use window_desktop::*;
        const PID_A: u32 = 0x7f00_0011;
        const PID_B: u32 = 0x7f00_0012;
        const TID: u64 = 0x7f00_0017;
        assert!(wwd_ensure_queue(PID_A, TID));
        assert!(wwd_has_queue(PID_A, TID));
        assert!(!wwd_ensure_queue(PID_B, TID));
        wwd_retire_thread(TID);
        assert!(!wwd_has_queue(PID_A, TID));
    }

    #[test]
    fn mix_format_decodes_as_stereo_float() {
        let mut bytes = [0; 40];
        assert_eq!(audio_wasapi::wau_mix_format(&mut bytes), 0);
        let format = audio_wasapi::wau_parse(&bytes);
        assert_eq!(
            (format.tag, format.channels, format.rate, format.stride),
            (3, 2, 48_000, 8)
        );
    }

    #[test]
    fn registry_handles_exclude_reserved_base_and_next_range() {
        use registry_store::wrg_is_registry_handle;
        assert!(!wrg_is_registry_handle(0x574b_0000_0000));
        assert!(wrg_is_registry_handle(0x574b_0000_0001));
        assert!(wrg_is_registry_handle(0x574b_ffff_ffff));
        assert!(!wrg_is_registry_handle(0x574c_0000_0000));
    }

    #[test]
    fn installer_crc32_matches_check_vector() {
        assert_eq!(nsis_installer::wns_crc32(b"123456789"), 0xcbf4_3926);
    }
}

#[cfg(test)]
mod linked_engines {
    use super::{api_tables::*, runtime_core::*};

    #[test]
    fn thread_snapshot_and_short_query() {
        let pid = 731;
        assert!(wrc_create(pid, 0));
        assert_eq!(wrc_thread_create(pid, 19, 0x2000, false).error, 0);
        assert!(wrc_thread_bind(pid, 19, 0x1000, 0, 0x4000, 0x8000));
        let thread = wrc_thread_info(pid, 19);
        let task = WatTask { teb: thread.teb, tid: thread.tid, ..Default::default() };
        let mut bytes = [0xcc; 48];
        let r = wat_nt_thread(task, 0, &mut bytes[..47]);
        assert_eq!((r.value, r.error), (48, 0xc0000004));
        assert_eq!(bytes, [0xcc; 48]);
        assert_eq!(wat_nt_thread(task, 0, &mut bytes).error, 0);
        assert_eq!(bytes[8..16], 0x1000u64.to_le_bytes());
        assert_eq!(bytes[24..32], 19u64.to_le_bytes());
        assert_eq!(wrc_thread_exit(pid, 19, 0).error, 0);
        assert!(wrc_retire(pid));
    }

    #[test]
    fn resolve_banks_and_bounds() {
        assert_eq!(wat_resolve(false, 0, &[17], &[], &[]), 17);
        assert_eq!(wat_resolve(true, 0, &[], &[], &[23]), 23);
        assert_eq!(wat_resolve(true, u32::MAX, &[], &[], &[23]), 0);
        let mut counts = [0; 3];
        for id in 0..1489 {
            let route = wat_route(false, id);
            counts[route.value as usize] += 1;
            assert_eq!(route.error, 0);
        }
        assert_eq!(counts[0], 498);
        assert_eq!(counts[1] + counts[2], 991);
    }
}
