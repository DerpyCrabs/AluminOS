#[repr(C, align(16))]
#[derive(Debug, Clone)]
pub struct Win64Context {
    _reserved_0: [u8; 48],
    pub context_flags: u32,
    pub mxcsr: u32,
    _reserved_38: [u8; 12],
    pub eflags: u32,
    _reserved_48: [u8; 48],
    pub rax: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rbx: u64,
    pub rsp: u64,
    pub rbp: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub rip: u64,
    _reserved_100: [u8; 160],
    pub xmm0: [u64; 2],
    pub xmm1: [u64; 2],
    pub xmm2: [u64; 2],
    pub xmm3: [u64; 2],
    pub xmm4: [u64; 2],
    pub xmm5: [u64; 2],
    pub xmm6: [u64; 2],
    pub xmm7: [u64; 2],
    pub xmm8: [u64; 2],
    pub xmm9: [u64; 2],
    pub xmm10: [u64; 2],
    pub xmm11: [u64; 2],
    pub xmm12: [u64; 2],
    pub xmm13: [u64; 2],
    pub xmm14: [u64; 2],
    pub xmm15: [u64; 2],
    _reserved_2a0: [u8; 560],
}
const _: () = {
    assert!(core::mem::offset_of!(Win64Context, context_flags) == 48);
    assert!(core::mem::offset_of!(Win64Context, mxcsr) == 52);
    assert!(core::mem::offset_of!(Win64Context, eflags) == 68);
    assert!(core::mem::offset_of!(Win64Context, rax) == 120);
    assert!(core::mem::offset_of!(Win64Context, rcx) == 128);
    assert!(core::mem::offset_of!(Win64Context, rdx) == 136);
    assert!(core::mem::offset_of!(Win64Context, rbx) == 144);
    assert!(core::mem::offset_of!(Win64Context, rsp) == 152);
    assert!(core::mem::offset_of!(Win64Context, rbp) == 160);
    assert!(core::mem::offset_of!(Win64Context, rsi) == 168);
    assert!(core::mem::offset_of!(Win64Context, rdi) == 176);
    assert!(core::mem::offset_of!(Win64Context, r8) == 184);
    assert!(core::mem::offset_of!(Win64Context, r9) == 192);
    assert!(core::mem::offset_of!(Win64Context, r10) == 200);
    assert!(core::mem::offset_of!(Win64Context, r11) == 208);
    assert!(core::mem::offset_of!(Win64Context, r12) == 216);
    assert!(core::mem::offset_of!(Win64Context, r13) == 224);
    assert!(core::mem::offset_of!(Win64Context, r14) == 232);
    assert!(core::mem::offset_of!(Win64Context, r15) == 240);
    assert!(core::mem::offset_of!(Win64Context, rip) == 248);
    assert!(core::mem::offset_of!(Win64Context, xmm0) == 416);
    assert!(core::mem::offset_of!(Win64Context, xmm1) == 432);
    assert!(core::mem::offset_of!(Win64Context, xmm2) == 448);
    assert!(core::mem::offset_of!(Win64Context, xmm3) == 464);
    assert!(core::mem::offset_of!(Win64Context, xmm4) == 480);
    assert!(core::mem::offset_of!(Win64Context, xmm5) == 496);
    assert!(core::mem::offset_of!(Win64Context, xmm6) == 512);
    assert!(core::mem::offset_of!(Win64Context, xmm7) == 528);
    assert!(core::mem::offset_of!(Win64Context, xmm8) == 544);
    assert!(core::mem::offset_of!(Win64Context, xmm9) == 560);
    assert!(core::mem::offset_of!(Win64Context, xmm10) == 576);
    assert!(core::mem::offset_of!(Win64Context, xmm11) == 592);
    assert!(core::mem::offset_of!(Win64Context, xmm12) == 608);
    assert!(core::mem::offset_of!(Win64Context, xmm13) == 624);
    assert!(core::mem::offset_of!(Win64Context, xmm14) == 640);
    assert!(core::mem::offset_of!(Win64Context, xmm15) == 656);
};
impl Win64Context {
    pub fn init() -> Self {
        Self {
            _reserved_0: [0; 48],
            context_flags: 0,
            mxcsr: 0,
            _reserved_38: [0; 12],
            eflags: 0,
            _reserved_48: [0; 48],
            rax: 0,
            rcx: 0,
            rdx: 0,
            rbx: 0,
            rsp: 0,
            rbp: 0,
            rsi: 0,
            rdi: 0,
            r8: 0,
            r9: 0,
            r10: 0,
            r11: 0,
            r12: 0,
            r13: 0,
            r14: 0,
            r15: 0,
            rip: 0,
            _reserved_100: [0; 160],
            xmm0: [0; 2],
            xmm1: [0; 2],
            xmm2: [0; 2],
            xmm3: [0; 2],
            xmm4: [0; 2],
            xmm5: [0; 2],
            xmm6: [0; 2],
            xmm7: [0; 2],
            xmm8: [0; 2],
            xmm9: [0; 2],
            xmm10: [0; 2],
            xmm11: [0; 2],
            xmm12: [0; 2],
            xmm13: [0; 2],
            xmm14: [0; 2],
            xmm15: [0; 2],
            _reserved_2a0: [0; 560],
        }
    }
}
const _: () = assert!(core::mem::size_of::<Win64Context>() == 1232);
impl Win64Context {
    fn reg(&mut self, n: u8) -> &mut u64 {
        match n {
            0 => &mut self.rax,
            1 => &mut self.rcx,
            2 => &mut self.rdx,
            3 => &mut self.rbx,
            4 => &mut self.rsp,
            5 => &mut self.rbp,
            6 => &mut self.rsi,
            7 => &mut self.rdi,
            8 => &mut self.r8,
            9 => &mut self.r9,
            10 => &mut self.r10,
            11 => &mut self.r11,
            12 => &mut self.r12,
            13 => &mut self.r13,
            14 => &mut self.r14,
            15 => &mut self.r15,
            _ => unreachable!(),
        }
    }
    fn xmm(&mut self, n: u8) -> &mut [u64; 2] {
        match n {
            0 => &mut self.xmm0,
            1 => &mut self.xmm1,
            2 => &mut self.xmm2,
            3 => &mut self.xmm3,
            4 => &mut self.xmm4,
            5 => &mut self.xmm5,
            6 => &mut self.xmm6,
            7 => &mut self.xmm7,
            8 => &mut self.xmm8,
            9 => &mut self.xmm9,
            10 => &mut self.xmm10,
            11 => &mut self.xmm11,
            12 => &mut self.xmm12,
            13 => &mut self.xmm13,
            14 => &mut self.xmm14,
            15 => &mut self.xmm15,
            _ => unreachable!(),
        }
    }
}
use crate::pe::{PeError, R, long, slice, word};
use alloc::vec::Vec;
pub const STATUS_ACCESS_VIOLATION: u32 = 0xC000_0005;
pub const STATUS_GUARD_PAGE_VIOLATION: u32 = 0x8000_0001;
pub const STATUS_STACK_OVERFLOW: u32 = 0xC000_00FD;
pub const STATUS_INTEGER_DIVIDE_BY_ZERO: u32 = 0xC000_0094;
pub const STATUS_ILLEGAL_INSTRUCTION: u32 = 0xC000_001D;
pub const EXCEPTION_CONTINUE_EXECUTION: i32 = -1;
pub const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
pub const EXCEPTION_EXECUTE_HANDLER: i32 = 1;
pub const EXCEPTION_NONCONTINUABLE: u32 = 0x1;
pub const EXCEPTION_UNWINDING: u32 = 0x2;
pub const EXCEPTION_EXIT_UNWIND: u32 = 0x4;
pub const EXCEPTION_TARGET_UNWIND: u32 = 0x20;
pub const EXCEPTION_COLLIDED_UNWIND: u32 = 0x40;
pub const STATUS_UNWIND: u32 = 0xC000_0027;
pub const STATUS_UNWIND_CONSOLIDATE: u32 = 0x8000_0029;
pub const STATUS_LONGJUMP: u32 = 0x8000_0026;
pub const DISPOSITION_CONTINUE_EXECUTION: i32 = 0;
pub const DISPOSITION_CONTINUE_SEARCH: i32 = 1;
pub const DISPOSITION_NESTED_EXCEPTION: i32 = 2;
pub const DISPOSITION_COLLIDED_UNWIND: i32 = 3;
pub const UNW_FLAG_EHANDLER: u8 = 1;
pub const UNW_FLAG_UHANDLER: u8 = 2;
pub const UNW_FLAG_CHAININFO: u8 = 4;
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DispatcherContext {
    pub control_pc: u64,
    pub image_base: u64,
    pub function_entry: u64,
    pub establisher_frame: u64,
    pub target_ip: u64,
    pub context_record: u64,
    pub language_handler: u64,
    pub handler_data: u64,
    pub history_table: u64,
    pub scope_index: u32,
    pub fill0: u32,
}
const _: () = {
    assert!(core::mem::size_of::<DispatcherContext>() == 80);
    assert!(core::mem::offset_of!(DispatcherContext, image_base) == 0x08);
    assert!(core::mem::offset_of!(DispatcherContext, function_entry) == 0x10);
    assert!(core::mem::offset_of!(DispatcherContext, establisher_frame) == 0x18);
    assert!(core::mem::offset_of!(DispatcherContext, target_ip) == 0x20);
    assert!(core::mem::offset_of!(DispatcherContext, context_record) == 0x28);
    assert!(core::mem::offset_of!(DispatcherContext, language_handler) == 0x30);
    assert!(core::mem::offset_of!(DispatcherContext, handler_data) == 0x38);
    assert!(core::mem::offset_of!(DispatcherContext, history_table) == 0x40);
    assert!(core::mem::offset_of!(DispatcherContext, scope_index) == 0x48);
};
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ExceptionRecord {
    pub exception_code: u32,
    pub exception_flags: u32,
    pub exception_record: u64,
    pub exception_address: u64,
    pub number_parameters: u32,
    pub _pad: u32,
    pub exception_information: [u64; 15],
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct RuntimeFunction {
    pub begin_address: u32,
    pub end_address: u32,
    pub unwind_info_address: u32,
}
fn function(b: &[u8]) -> R<RuntimeFunction> {
    Ok(RuntimeFunction {
        begin_address: long(b, 0)?,
        end_address: long(b, 4)?,
        unwind_info_address: long(b, 8)?,
    })
}
pub fn lookup_runtime_function_index(pdata: &[u8], rva: u32) -> Option<(usize, RuntimeFunction)> {
    let (mut lo, mut hi) = (0, pdata.len() / 12);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let f = function(&pdata[mid * 12..]).ok()?;
        if rva < f.begin_address {
            hi = mid
        } else if rva >= f.end_address {
            lo = mid + 1
        } else {
            return Some((mid, f));
        }
    }
    None
}
pub fn lookup_runtime_function(pdata: &[u8], rva: u32) -> Option<RuntimeFunction> {
    lookup_runtime_function_index(pdata, rva).map(|(_, f)| f)
}
#[derive(Debug)]
pub struct ScopeRecord {
    pub begin_address: u32,
    pub end_address: u32,
    pub handler_address: u32,
    pub jump_target: u32,
}
#[derive(Debug)]
pub struct UnwindCode {
    pub code_offset: u8,
    pub opcode: u8,
    pub info: u8,
    pub operand: u32,
}
#[derive(Debug)]
pub struct UnwindInfo {
    pub version: u8,
    pub flags: u8,
    pub size_of_prolog: u8,
    pub count_of_codes: u8,
    pub frame_register: u8,
    pub frame_offset: u8,
    pub unwind_codes: Vec<UnwindCode>,
    pub handler_rva: Option<u32>,
    pub handler_data_rva: Option<u32>,
    pub scopes: Vec<ScopeRecord>,
    pub chained: Option<RuntimeFunction>,
}
impl UnwindInfo {
    pub fn parse(image: &[u8], unwind_rva: u32) -> R<Self> {
        let at = unwind_rva as usize;
        let h = slice(image, at, 4)?;
        let version = h[0] & 7;
        let flags = h[0] >> 3;
        if (version != 1 && version != 2) || flags > 4 {
            return Err(PeError::Unsupported);
        }
        let count = h[2] as usize;
        let raw = slice(image, at + 4, count * 2)?;
        let mut pos = 0;
        let mut unwind_codes = Vec::new();
        while pos < raw.len() {
            let code_offset = raw[pos];
            let opcode = raw[pos + 1] & 15;
            let info = raw[pos + 1] >> 4;
            pos += 2;
            let slots = match (opcode, info) {
                (0 | 2 | 3 | 6 | 10, _) => 0,
                (1, 0) | (4 | 8, _) => 1,
                (1, 1) | (5 | 7 | 9, _) => 2,
                _ => return Err(PeError::Unsupported),
            };
            let operand = match slots {
                1 => word(raw, pos)? as u32,
                2 => long(raw, pos)?,
                _ => 0,
            };
            pos += slots * 2;
            unwind_codes.push(UnwindCode {
                code_offset,
                opcode,
                info,
                operand,
            })
        }
        let tail = at + 4 + count.next_multiple_of(2) * 2;
        let mut scopes = Vec::new();
        let mut handler_rva = None;
        let mut handler_data_rva = None;
        let mut chained = None;
        if flags == 4 {
            chained = Some(function(slice(image, tail, 12)?)?)
        } else if flags != 0 {
            handler_rva = Some(long(image, tail)?);
            let data_at = tail.checked_add(4).ok_or(PeError::Bounds)?;
            if data_at <= image.len() {
                handler_data_rva = u32::try_from(data_at).ok();
            }
            // C SEH (__C_specific_handler) stores a scope table at tail+4, whereas
            // C++ (__CxxFrameHandler3/4) stores a FuncInfo RVA. Parse scopes best-effort
            // without failing on non-C handler data.
            if let Ok(n) = long(image, data_at) {
                let n = n as usize;
                if n <= 256 {
                    if let Some(byte_len) = n.checked_mul(16) {
                        if let Ok(table) = slice(image, data_at + 4, byte_len) {
                            for s in table.chunks_exact(16) {
                                scopes.push(ScopeRecord {
                                    begin_address: long(s, 0)?,
                                    end_address: long(s, 4)?,
                                    handler_address: long(s, 8)?,
                                    jump_target: long(s, 12)?,
                                })
                            }
                        }
                    }
                }
            }
        }
        Ok(Self {
            version,
            flags,
            size_of_prolog: h[1],
            count_of_codes: h[2],
            frame_register: h[3] & 15,
            frame_offset: h[3] >> 4,
            unwind_codes,
            handler_rva,
            handler_data_rva,
            scopes,
            chained,
        })
    }
}
#[derive(Debug, Clone)]
pub struct UnwindStep {
    pub return_ip: u64,
    pub establisher_frame: u64,
    pub flags: u8,
    pub in_prolog: bool,
    pub handler_rva: Option<u32>,
    pub handler_data_rva: Option<u32>,
    pub saved_int: [u64; 16],
    pub saved_xmm: [u64; 16],
}
pub fn virtual_unwind_detailed(
    image: &[u8],
    module_base: u64,
    func: &RuntimeFunction,
    ctx: &mut Win64Context,
    read_u64: &dyn Fn(u64) -> Option<u64>,
) -> R<UnwindStep> {
    let add = |a: u64, b: u64| a.checked_add(b).ok_or(PeError::Bounds);
    let read = |a| read_u64(a).ok_or(PeError::Bounds);
    let mut next = ctx.clone();
    let mut f = *func;
    let mut visited = Vec::new();
    let mut offset = next
        .rip
        .checked_sub(add(module_base, f.begin_address as u64)?)
        .ok_or(PeError::Bounds)?;
    let mut saved_int = [0u64; 16];
    let mut saved_xmm = [0u64; 16];
    let mut establisher_frame;
    let mut in_prolog = false;
    let final_flags;
    let final_handler_rva;
    let final_handler_data_rva;
    let mut mach_frame = false;
    let mut first = true;
    loop {
        if visited.contains(&f.unwind_info_address) {
            return Err(PeError::Invalid);
        }
        visited.push(f.unwind_info_address);
        let u = UnwindInfo::parse(image, f.unwind_info_address)?;
        if first {
            in_prolog = offset < u.size_of_prolog as u64;
            first = false;
        }
        let fp_established = u.frame_register != 0
            && (offset >= u.size_of_prolog as u64
                || u.unwind_codes
                    .iter()
                    .any(|c| c.opcode == 3 && c.code_offset as u64 <= offset));
        establisher_frame = if fp_established {
            next.reg(u.frame_register)
                .checked_sub(u.frame_offset as u64 * 16)
                .ok_or(PeError::Bounds)?
        } else {
            next.rsp
        };
        for c in &u.unwind_codes {
            if c.opcode == 6 || c.opcode == 7 {
                continue;
            }
            if c.code_offset as u64 > offset {
                continue;
            }
            let op = c.operand as u64;
            match c.opcode {
                0 => {
                    let at = next.rsp;
                    *next.reg(c.info) = read(at)?;
                    if saved_int[c.info as usize] == 0 {
                        saved_int[c.info as usize] = at;
                    }
                    next.rsp = add(next.rsp, 8)?
                }
                1 => next.rsp = add(next.rsp, if c.info == 0 { op * 8 } else { op })?,
                2 => next.rsp = add(next.rsp, 8 + c.info as u64 * 8)?,
                3 => {
                    next.rsp = next
                        .reg(u.frame_register)
                        .checked_sub(u.frame_offset as u64 * 16)
                        .ok_or(PeError::Bounds)?
                }
                4 | 5 => {
                    let at = add(next.rsp, if c.opcode == 4 { op * 8 } else { op })?;
                    *next.reg(c.info) = read(at)?;
                    if saved_int[c.info as usize] == 0 {
                        saved_int[c.info as usize] = at;
                    }
                }
                8 | 9 => {
                    let at = add(next.rsp, if c.opcode == 8 { op * 16 } else { op })?;
                    *next.xmm(c.info) = [read(at)?, read(add(at, 8)?)?];
                    if saved_xmm[c.info as usize] == 0 {
                        saved_xmm[c.info as usize] = at;
                    }
                }
                10 => {
                    let delta = if c.info != 0 { 8 } else { 0 };
                    next.rip = read(add(next.rsp, delta)?)?;
                    next.rsp = read(add(next.rsp, delta + 24)?)?;
                    mach_frame = true;
                }
                _ => return Err(PeError::Unsupported),
            }
        }
        if let Some(parent) = u.chained {
            f = parent;
            offset = u64::MAX
        } else {
            final_flags = u.flags;
            final_handler_rva = u.handler_rva;
            final_handler_data_rva = u.handler_data_rva;
            break;
        }
    }
    if !mach_frame {
        next.rip = read(next.rsp)?;
        next.rsp = add(next.rsp, 8)?;
    }
    *ctx = next;
    Ok(UnwindStep {
        return_ip: ctx.rip,
        establisher_frame,
        flags: final_flags,
        in_prolog,
        handler_rva: final_handler_rva,
        handler_data_rva: final_handler_data_rva,
        saved_int,
        saved_xmm,
    })
}
pub fn virtual_unwind_step(
    image: &[u8],
    module_base: u64,
    func: &RuntimeFunction,
    ctx: &mut Win64Context,
    read_u64: &dyn Fn(u64) -> Option<u64>,
) -> R<u64> {
    virtual_unwind_detailed(image, module_base, func, ctx, read_u64).map(|step| step.return_ip)
}

/// Advance a diagnostic stack walk by one x64 frame. No handler is invoked.
/// A leaf without a runtime function has its return address at RSP.
pub fn walk_frame(
    image: &[u8],
    base: u64,
    pdata_rva: u32,
    pdata_size: u32,
    ctx: &mut Win64Context,
    read_stack: &dyn Fn(u64) -> Option<u64>,
) -> Option<()> {
    let rva = u32::try_from(ctx.rip.checked_sub(base)?).ok()?;
    if rva as usize >= image.len() { return None; }
    let start = pdata_rva as usize;
    let pdata = image.get(start..start.checked_add(pdata_size as usize)?)?;
    let sp = ctx.rsp;
    if let Some((_, entry)) = lookup_runtime_function_index(pdata, rva) {
        virtual_unwind_step(image, base, &entry, ctx, read_stack).ok()?;
    } else {
        let next = sp.checked_add(8)?;
        ctx.rip = read_stack(sp)?;
        ctx.rsp = next;
    }
    (ctx.rsp > sp && ctx.rip != 0).then_some(())
}

/// Find the PE continuation for a nested search which just left a language
/// handler. The subsequent unwind must still be able to visit the same frame.
pub fn dispatch_parent<'a>(
    saved: &'a [Win64Context],
    rsp: u64,
    stack: &core::ops::Range<u64>,
) -> Option<&'a Win64Context> {
    if !stack.contains(&rsp) { return None; }
    saved.iter().rev().find(|frame| frame.rsp > rsp && stack.contains(&frame.rsp))
}

#[test]
fn nested_search_skips_its_own_frame_and_preserves_the_cleanup_target() {
    let frame = |rsp| {
        let mut ctx=Win64Context::init();
        ctx.rsp=rsp;
        ctx
    };
    let saved = [frame(0xa000), frame(0x9000), frame(0x4000)];
    let stack=0x2000..0xb000;
    let parent=|rsp| dispatch_parent(&saved,rsp,&stack).map(|ctx|ctx.rsp);
    assert_eq!(parent(0x4000),Some(0x9000));
    assert_eq!(parent(0x5000),Some(0x9000));
    assert_eq!(parent(0x9000),Some(0xa000));
    assert_eq!(parent(0xa000),None);
    assert_eq!(parent(0x1000),None);
}
