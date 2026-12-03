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
