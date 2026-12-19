use aluminos_win64::{abi::*, loader::LoadedImagePlan, pe::*, seh::*, teb::*};
use core::mem::{offset_of, size_of};
const BASE: u64 = 0x140000000;
fn put(b: &mut [u8], at: usize, bytes: &[u8]) {
    b[at..at + bytes.len()].copy_from_slice(bytes)
}
fn w(b: &mut [u8], at: usize, v: u16) {
    put(b, at, &v.to_le_bytes())
}
fn l(b: &mut [u8], at: usize, v: u32) {
    put(b, at, &v.to_le_bytes())
}
fn q(b: &mut [u8], at: usize, v: u64) {
    put(b, at, &v.to_le_bytes())
}
fn fixture() -> Vec<u8> {
    let mut bytes = vec![0; 0x1200];
    let b = &mut bytes[..];
    put(b, 0, b"MZ");
    l(b, 60, 128);
    put(b, 128, b"PE\0\0");
    w(b, 132, 0x8664);
    w(b, 134, 7);
    w(b, 148, 240);
    let o = 152;
    w(b, o, 0x20b);
    l(b, o + 16, 0x1000);
    q(b, o + 24, BASE);
    l(b, o + 32, 4096);
    l(b, o + 36, 512);
    l(b, o + 56, 0x8000);
    l(b, o + 60, 0x400);
    l(b, o + 108, 16);
    for (i, rva, size) in [
        (0, 0x2000, 96),
        (1, 0x6000, 40),
        (3, 0x4000, 12),
        (5, 0x5000, 32),
        (9, 0x7000, 40),
    ] {
        l(b, o + 112 + 8 * i, rva);
        l(b, o + 116 + 8 * i, size)
    }
    for (i, (name, flags)) in [
        (".text", 0x60000020),
        (".rdata", 0x40000040),
        (".data", 0xc0000040),
        (".pdata", 0x40000040),
        (".reloc", 0x40000040),
        (".idata", 0xc0000040),
        (".tls", 0xc0000040),
    ]
    .iter()
    .enumerate()
    {
        let s = o + 240 + 40 * i;
        put(b, s, name.as_bytes());
        l(b, s + 8, 512);
        l(b, s + 12, ((1 + i) * 4096) as u32);
        l(b, s + 16, 512);
        l(b, s + 20, (0x400 + i * 512) as u32);
        l(b, s + 36, *flags)
    }
    let e = 0x600;
    for (i, v) in [
        (16, 5),
        (20, 1),
        (24, 1),
        (28, 0x2030),
        (32, 0x2034),
        (36, 0x2038),
        (48, 0x1000),
        (52, 0x2040),
    ] {
        l(b, e + i, v)
    }
    put(b, e + 64, b"Example\0");
    q(b, 0x800, BASE + 0x1000);
    l(b, 0x808, 0x1234);
    l(b, 0xa00, 0x1000);
    l(b, 0xa04, 0x1100);
    l(b, 0xa08, 0x2080);
    put(b, e + 128, &[9, 5, 2, 0, 5, 0x32, 1, 0x30]);
    l(b, e + 136, 0x1080);
    l(b, e + 140, 1);
    l(b, e + 144, 0x1000);
    l(b, e + 148, 0x1010);
    l(b, e + 152, 1);
    l(b, e + 156, 0x1050);
    l(b, 0xc00, 0x3000);
    l(b, 0xc04, 16);
    w(b, 0xc08, 0xa000);
    w(b, 0xc0a, 0x3008);
    // Relocate the TLS descriptor, followed by its callback pointer.
    l(b, 0xc10, 0x7000);
    l(b, 0xc14, 20);
    for (i, v) in [0xa000, 0xa008, 0xa010, 0xa018, 0xa050, 0]
        .into_iter()
        .enumerate()
    {
        w(b, 0xc18 + i * 2, v)
    }
    l(b, o + 116 + 5 * 8, 36);
    let d = 0xe00;
    l(b, d, 0x6040);
    l(b, d + 12, 0x6080);
    l(b, d + 16, 0x6060);
    q(b, d + 64, 0x60a0);
    q(b, d + 72, (1 << 63) | 12);
    put(b, d + 128, b"KERNEL32.dll\0");
    put(b, d + 162, b"WriteFile\0");
    for (i, v) in [
        (0, 0x7040),
        (8, 0x7044),
        (16, 0x7048),
        (24, 0x7050),
        (80, 0x1000),
    ] {
        q(b, 0x1000 + i, BASE + v)
    }
    l(b, 0x1020, 8);
    put(b, 0x1040, b"init");
    bytes
}
#[test]
fn load_and_unwind() {
    let bytes = fixture();
    let pe = PeImage::parse(&bytes).unwrap();
    assert_eq!(pe.sections.len(), 7);
    assert_eq!(pe.sections[0].access(), SectionAccess::ReadExecute);
    assert_eq!(pe.sections[2].access(), SectionAccess::ReadWrite);
    let base = BASE + 0x10000;
    let plan = LoadedImagePlan::prepare(&pe, base, &mut |dll, s| {
        assert_eq!(dll, "KERNEL32.dll");
        match s {
            ImportSymbol::Name("WriteFile") => Some(101),
            ImportSymbol::Ordinal(12) => Some(102),
            _ => None,
        }
    })
    .unwrap();
    let b = &plan.image;
    assert_eq!(b[0x3000..0x3008], (base + 0x1000).to_le_bytes());
    assert_eq!(b[0x3008..0x300c], 0x11234u32.to_le_bytes());
    assert_eq!(b[0x6060..0x6068], 101u64.to_le_bytes());
    assert_eq!(b[0x6068..0x6070], 102u64.to_le_bytes());
    assert_eq!(plan.tls_template, b"init");
    let tls = plan.tls.unwrap();
    assert_eq!(tls.callback_vas, [base + 0x1000]);
    assert_eq!(tls.size_of_zero_fill, 8);
    for sym in [ImportSymbol::Name("Example"), ImportSymbol::Ordinal(5)] {
        assert_eq!(
            find_export(b, pe.directories[0], sym).unwrap(),
            Some(0x1000)
        )
    }
    let pdata = &b[plan.pdata];
    let f = lookup_runtime_function(pdata, 0x1005).unwrap();
    assert!(lookup_runtime_function(pdata, 0x1100).is_none());
    let u = UnwindInfo::parse(b, f.unwind_info_address).unwrap();
    assert_eq!(u.handler_rva, Some(0x1080));
    assert_eq!(u.scopes[0].jump_target, 0x1050);
    let mut c = Win64Context::init();
    c.rsp = 0x8000;
    c.rip = base + 0x1005;
    assert_eq!(
        virtual_unwind_step(b, base, &f, &mut c, &|a| match a {
            0x8020 => Some(32),
            0x8028 => Some(99),
            _ => None,
        })
        .unwrap(),
        99
    );
    assert_eq!((c.rbx, c.rsp), (32, 0x8030))
}
#[test]
fn malformed() {
    let mut bytes = fixture();
    assert!(PeImage::parse(&bytes[..100]).is_err());
    bytes[0xc09] = 0xf0;
    let pe = PeImage::parse(&bytes).unwrap();
    assert!(matches!(
        LoadedImagePlan::prepare(&pe, BASE + 4096, &mut |_, _| None),
        Err(PeError::Unsupported)
    ))
}
#[test]
fn prepare_into_populates_caller_buffer_without_heap_copy() {
    let bytes = fixture();
    let pe = PeImage::parse(&bytes).unwrap();
    let base = BASE + 0x10000;
    let mut dest = vec![0xAAu8; pe.size_of_image as usize + 64];
    let plan = LoadedImagePlan::prepare_into(&pe, base, &mut dest, &mut |dll, s| {
        assert_eq!(dll, "KERNEL32.dll");
        match s {
            ImportSymbol::Name("WriteFile") => Some(101),
            ImportSymbol::Ordinal(12) => Some(102),
            _ => None,
        }
    })
    .unwrap();
    assert!(plan.image.is_empty());
    assert_eq!(dest[0x3000..0x3008], (base + 0x1000).to_le_bytes());
    assert_eq!(dest[0x6060..0x6068], 101u64.to_le_bytes());
    assert_eq!(dest[0x6068..0x6070], 102u64.to_le_bytes());
    assert_eq!(plan.tls_template, b"init");
    assert!(dest[pe.size_of_image as usize..].iter().all(|&b| b == 0xAA));
    let mut short = vec![0u8; (pe.size_of_image as usize).saturating_sub(1)];
    assert!(matches!(
        LoadedImagePlan::prepare_into(&pe, base, &mut short, &mut |_, _| Some(1)),
        Err(PeError::Bounds)
    ));
}
#[test]
fn runtime_layout_and_dispatch() {
    assert_eq!(offset_of!(Teb, tls_slots), 0x1480);
    assert_eq!(offset_of!(Peb, os_platform_id), 0x124);
    assert_eq!(offset_of!(ExceptionRecord, exception_information), 32);
    assert_eq!(size_of::<ExceptionRecord>(), 152);
    assert_eq!(offset_of!(Win64Context, xmm15), 0x290);
    assert_eq!(size_of::<Win64Context>(), 1232);
    let teb = Teb::init(1, 2, 3, 4, 5, 6);
    assert_eq!(teb.client_id_thread, 6);
    assert_eq!(Peb::init(BASE, 4).number_of_processors, 4);
    let mut t = TlsTable::new();
    for i in 0..64 {
        assert_eq!(t.alloc(), Some(i))
    }
    assert_eq!(t.alloc(), None);
    assert!(t.set(63, 47));
    assert_eq!(t.get(63), Some(47));
    assert!(t.free(63));
    assert_eq!(t.get(63), None);
    assert_eq!(t.alloc(), Some(63));
    assert_eq!(t.get(63), Some(0));
    let mut v = VehRegistry::new();
    let h = v.add(false, 7);
    v.add(true, 8);
    assert_eq!(v.iter().map(|p| p.1).collect::<Vec<_>>(), [8, 7]);
    assert!(v.remove(h));
    assert!(!v.remove(h));
    assert_eq!(
        Win32Api::lookup("KeRnEl32.DlL", "Sleep"),
        Some(Win32Api::Sleep)
    );
    assert_eq!(
        Win32Api::lookup("NTDLL.DLL", "RtlVirtualUnwind"),
        Some(Win32Api::RtlVirtualUnwind)
    );
    assert_eq!(Win32Api::lookup("kernel32.dll", "sleep"), None);
}

#[test]
fn unwind_saved_registers_and_frame_pointer() {
    // Restore from the frame, reverse a 64-byte allocation, then pop the caller.
    let mut image = vec![0; 64];
    put(
        &mut image,
        0,
        &[
            1, 10, 14, 0x15, 10, 3, 9, 0x64, 2, 0, 8, 0x75, 24, 0, 0, 0, 7, 0x68, 2, 0, 6, 0x79,
            48, 0, 0, 0, 5, 1, 8, 0, 4, 0x30,
        ],
    );
    let f = RuntimeFunction {
        begin_address: 0,
        end_address: 64,
        unwind_info_address: 0,
    };
    let mut c = Win64Context::init();
    c.rip = 16;
    c.rbp = 0x1010;
    virtual_unwind_step(&image, 0, &f, &mut c, &|a| Some(a)).unwrap();
    assert_eq!((c.rsi, c.rdi, c.rbx), (0x1010, 0x1018, 0x1040));
    assert_eq!(c.xmm6, [0x1020, 0x1028]);
    assert_eq!(c.xmm7, [0x1030, 0x1038]);
    assert_eq!((c.rip, c.rsp), (0x1048, 0x1050));
}

#[test]
fn partial_prolog_and_failed_reads() {
    let image = [1, 8, 4, 0, 8, 0x11, 0, 1, 0, 0, 1, 0x30];
    let f = RuntimeFunction {
        begin_address: 0,
        end_address: 32,
        unwind_info_address: 0,
    };
    let mut c = Win64Context::init();
    c.rip = 1;
    c.rsp = 0x100;
    assert!(virtual_unwind_step(&image, 0, &f, &mut c, &|_| None).is_err());
    assert_eq!((c.rip, c.rsp), (1, 0x100));
    virtual_unwind_step(&image, 0, &f, &mut c, &|a| Some(a)).unwrap();
    assert_eq!((c.rbx, c.rip, c.rsp), (0x100, 0x108, 0x110));
    c.rip = 8;
    c.rsp = 0x100;
    virtual_unwind_step(&image, 0, &f, &mut c, &|a| Some(a)).unwrap();
    assert_eq!((c.rbx, c.rip, c.rsp), (0x200, 0x208, 0x210));
}

#[test]
fn cxx_eh_handler_data_v2_epilog_and_establisher_frame() {
    // Emulates MSVC __GSHandlerCheck_EH4: flags=3 (EHANDLER|UHANDLER),
    // version=2 with UWOP_EPILOG, UWOP_SET_FPREG with non-zero info (seen in CP2077),
    // and C++ FuncInfo RVA (0x049acadc) at tail+4 instead of a C SEH scope count.
    let mut image = vec![0u8; 64];
    // header: ver=2 | flags=3<<3 = 0x1a, prolog=0x10, count=4, frame_reg=5(rbp) | frame_off=2<<4 = 0x25
    // codes:
    //   slot 0: offset=0x20, UWOP_EPILOG (op=6, info=1)
    //   slot 1: offset=0x10, UWOP_SET_FPREG (op=3, info=5)
    //   slot 2: offset=0x08, UWOP_ALLOC_SMALL (op=2, info=3 => 32 bytes)
    //   slot 3: offset=0x04, UWOP_PUSH_NONVOL rbx (op=0, info=3)
    // tail at 4 + 4*2 = 12: handler_rva=0xedd0, handler_data=[0x049acadc, 0x31a]
    put(
        &mut image,
        0,
        &[
            0x1a, 0x10, 4, 0x25, 0x20, 0x16, 0x10, 0x53, 0x08, 0x32, 0x04, 0x30,
        ],
    );
    put(&mut image, 12, &0x0000_edd0u32.to_le_bytes());
    put(&mut image, 16, &0x049a_cadcu32.to_le_bytes());
    put(&mut image, 20, &0x0000_031au32.to_le_bytes());

    let u = UnwindInfo::parse(&image, 0).unwrap();
    assert_eq!(u.version, 2);
    assert_eq!(u.flags, UNW_FLAG_EHANDLER | UNW_FLAG_UHANDLER);
    assert_eq!(u.handler_rva, Some(0xedd0));
    assert_eq!(u.handler_data_rva, Some(16));
    assert!(u.scopes.is_empty());

    let f = RuntimeFunction {
        begin_address: 0x1000,
        end_address: 0x1200,
        unwind_info_address: 0,
    };
    let mut c = Win64Context::init();
    c.rip = 0x1000_1040;
    c.rsp = 0x7000;
    c.rbp = 0x7060; // fp base = 0x7060 - 2*16 = 0x7040
    let step = virtual_unwind_detailed(&image, 0x1000_0000, &f, &mut c, &|a| Some(a)).unwrap();
    assert!(!step.in_prolog);
    assert_eq!(step.establisher_frame, 0x7040);
    assert_eq!(step.handler_rva, Some(0xedd0));
    assert_eq!(step.handler_data_rva, Some(16));
    // after SET_FPREG (rsp=0x7040) + ALLOC_SMALL(32 => 0x7060) + PUSH rbx ([0x7060], rsp=0x7068) + ret ([0x7068], rsp=0x7070)
    assert_eq!(step.saved_int[3], 0x7060);
    assert_eq!((c.rbx, c.rip, c.rsp), (0x7060, 0x7068, 0x7070));

    // Also verify frame_register == 0 uses PRE-unwind RSP as establisher_frame (needed by __GSHandlerCheckCommon).
    image[3] = 0; // frame_reg = 0
    image[6] = 0x08;
    image[7] = 0x06; // replace SET_FPREG with no-op EPILOG
    let mut c2 = Win64Context::init();
    c2.rip = 0x1000_1040;
    c2.rsp = 0x7000;
    let step2 = virtual_unwind_detailed(&image, 0x1000_0000, &f, &mut c2, &|a| Some(a)).unwrap();
    assert_eq!(step2.establisher_frame, 0x7000);
    assert_eq!((c2.rbx, c2.rip, c2.rsp), (0x7020, 0x7028, 0x7030));
}

#[test]
fn diagnostic_walk_reads_leaf_then_pdata_and_stops_at_stack_boundary() {
    let mut image = [0; 512];
    l(&mut image, 32, 0x100);
    l(&mut image, 36, 0x120);
    l(&mut image, 40, 64);
    put(&mut image, 64, &[1, 4, 1, 0, 4, 0x32, 0, 0]); // UWOP_ALLOC_SMALL, 32 bytes
    let mut ctx = Win64Context::init();
    ctx.rip = BASE + 0x80;
    ctx.rsp = 0x8000;
    let read = |addr| match addr {
        0x8000 => Some(BASE + 0x118),
        0x8028 => Some(BASE + 0x90),
        _ => None,
    };
    walk_frame(&image, BASE, 32, 12, &mut ctx, &read).unwrap();
    assert_eq!((ctx.rip, ctx.rsp), (BASE + 0x118, 0x8008));
    walk_frame(&image, BASE, 32, 12, &mut ctx, &read).unwrap();
    assert_eq!((ctx.rip, ctx.rsp), (BASE + 0x90, 0x8030));
    assert!(walk_frame(&image, BASE, 32, 12, &mut ctx, &read).is_none());
    assert!(walk_frame(&image, BASE, 510, 12, &mut ctx, &read).is_none());
}

#[test]
fn file_imports_distinguish_delayed_thunks_and_reject_invalid_rvas() {
    let mut bytes = fixture();
    l(&mut bytes, 152 + 112 + 13 * 8, 0x6100);
    l(&mut bytes, 152 + 116 + 13 * 8, 64);
    for (offset, value) in [(0, 1), (4, 0x6080), (12, 0x6180), (16, 0x6040)] {
        l(&mut bytes, 0xf00 + offset, value);
    }
    let pe = PeImage::parse(&bytes).unwrap();
    let normal = pe.file_imports(false).unwrap();
    let delay = pe.file_imports(true).unwrap();
    assert_eq!(delay.len(), 1);
    assert_eq!(delay[0].dll, "KERNEL32.dll");
    assert_eq!(delay[0].symbols, normal[0].symbols);
    assert_eq!(delay[0].symbols[1], ImportSymbol::Ordinal(12));
    assert_eq!(delay[0].first_thunk, 0x6180);
    l(&mut bytes, 0xf10, 0x61fc);
    assert_eq!(PeImage::parse(&bytes).unwrap().file_imports(true).unwrap_err(), PeError::Bounds);
    l(&mut bytes, 0xf00, 0);
    assert_eq!(PeImage::parse(&bytes).unwrap().file_imports(true).unwrap_err(), PeError::Unsupported);
}

#[test]
fn isolated_loader_resolves_cycles_ordinals_and_forwarders_before_entry() {
    use aluminos_win64::isolated::{Gates, Images};
    let bytes = fixture();
    let mut exe = PeImage::parse(&bytes).unwrap();
    exe.imports_dlls = vec!["a.dll".into()];
    assert_eq!(exe.tls_storage(), Ok(12));
    let mut a = PeImage::parse(&bytes).unwrap();
    a.is_dll = true;
    a.imports_dlls = vec!["B.dll".into()];
    let mut b = PeImage::parse(&bytes).unwrap();
    b.is_dll = true;
    b.imports_dlls = vec!["A.dll".into()];
    std::sync::Arc::make_mut(b.exports.as_mut().unwrap()).entries[0].target = ExportTarget::Forwarder("a.#5".into());
    let mut gates = Gates::new(BASE + 0x30000);
    {
        let images = Images::new(&exe, [("a.dll", &a), ("b.dll", &b)].into_iter()).unwrap();
        assert_eq!(images.initialization_order(), [2, 1, 0]);
        assert_eq!(images.tls_bytes, 48);
        assert_eq!(images.files[1].tls, 16);
        let direct = images.resolve(BASE, &mut gates, "a.dll", ImportSymbol::Ordinal(5), 0);
        assert_eq!(direct, Some(BASE + 0x11000));
        assert_eq!(
            images.resolve(BASE, &mut gates, "B.DLL", ImportSymbol::Name("Example"), 0),
            direct
        );
    }
    std::sync::Arc::make_mut(a.exports.as_mut().unwrap()).entries[0].target = ExportTarget::Forwarder("b.Example".into());
    let images = Images::new(&exe, [("a.dll", &a), ("b.dll", &b)].into_iter()).unwrap();
    assert_eq!(images.resolve(BASE, &mut gates, "a.dll", ImportSymbol::Ordinal(5), 0), None);
    let mut truncated = fixture();
    q(&mut truncated, 0x1008, BASE);
    assert_eq!(PeImage::parse(&truncated).unwrap().tls_storage(), Err(PeError::Invalid));
}

#[test]
fn resource_lookup_checks_each_directory_and_the_leaf_section() {
    let mut b = fixture();
    l(&mut b, 152 + 112 + 16, 0x3100);
    l(&mut b, 152 + 116 + 16, 88);
    for (offset, id, next) in [(0, 16, 0x80000018), (24, 1, 0x80000030), (48, 1033, 72)] {
        let at = 0x900 + offset;
        w(&mut b, at + 14, 1);
        l(&mut b, at + 16, id);
        l(&mut b, at + 20, next);
    }
    l(&mut b, 0x948, 0x3180);
    l(&mut b, 0x94c, 4);
    put(&mut b, 0x980, b"data");
    let pe = PeImage::parse(&b).unwrap();
    assert_eq!(pe.resource(16, 1), Some(&b"data"[..]));
    assert_eq!(pe.resource(16, 2), None);
    l(&mut b, 0x94c, 129);
    assert_eq!(PeImage::parse(&b).unwrap().resource(16, 1), None);
    l(&mut b, 0x914, 0x8000ffff);
    assert_eq!(PeImage::parse(&b).unwrap().resource(16, 1), None);
}

#[test]
fn parsed_pe_shares_only_immutable_metadata() {
    use aluminos_win64::pe::ParsedPe;
    use std::sync::Arc;
    let file = ParsedPe::parse(Arc::new(fixture())).unwrap();
    let mut changed = fixture();
    changed[0] = 0;
    assert!(file.image_for(&Arc::new(changed)).is_none());
    let current = Arc::new(fixture());
    let a = file.image_for(&current).unwrap();
    let b = file.image();
    let exports = a.exports.as_ref().unwrap();
    assert!(Arc::ptr_eq(exports, b.exports.as_ref().unwrap()));
    assert_eq!(exports.find_by_name("Example"), exports.find_by_ordinal(5));
    assert!(exports.find_by_name("Example").is_some());
    assert_eq!(exports.find_by_name("example"), None);
    assert_eq!(exports.find_by_ordinal(4), None);
    let load = |base| LoadedImagePlan::prepare(&file.image(), base, &mut |_, _| Some(base)).unwrap();
    let first = load(BASE);
    let next = load(BASE + 0x10000);
    assert_ne!(first.image[0x3000..0x3008], next.image[0x3000..0x3008]);
    assert!(Arc::ptr_eq(&first.exports.unwrap(), &next.exports.unwrap()));
}
