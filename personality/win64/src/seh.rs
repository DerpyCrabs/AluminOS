use crate::derpl_ffi::pe_loader::{
    self as ffi, WpeCode, WpeFunction, WpeRange, WpeStep, WpeUnwind, safe,
};
use crate::pe::{PeError, R, check};
use alloc::vec::Vec;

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
    fn registers(&mut self, mut visit: impl FnMut(usize, &mut u64)) {
        macro_rules! registers {
            ($($reg:ident),*) => { $(visit(core::mem::offset_of!(Self,$reg), &mut self.$reg);)* }
        }
        registers!(
            rax, rcx, rdx, rbx, rsp, rbp, rsi, rdi, r8, r9, r10, r11, r12, r13, r14, r15, rip
        );
        macro_rules! vectors {
            ($($reg:ident),*) => { $(
                visit(core::mem::offset_of!(Self,$reg), &mut self.$reg[0]);
                visit(core::mem::offset_of!(Self,$reg) + 8, &mut self.$reg[1]);
            )* }
        }
        vectors!(
            xmm0, xmm1, xmm2, xmm3, xmm4, xmm5, xmm6, xmm7, xmm8, xmm9, xmm10, xmm11, xmm12, xmm13,
            xmm14, xmm15
        );
    }

    fn advance(
        &mut self,
        read: &dyn Fn(u64) -> Option<u64>,
        mut run: impl FnMut(&mut [u8], &[u8], &mut u64) -> u32,
    ) -> R<()> {
        const NEED_WORD: u32 = 6;
        let mut bytes = [0; core::mem::size_of::<Self>()];
        self.registers(|at, reg| bytes[at..at + 8].copy_from_slice(&reg.to_le_bytes()));
        let mut words = Vec::new();
        let mut address = 0;
        loop {
            let status = run(&mut bytes, &words, &mut address);
            if status != NEED_WORD {
                check(status)?;
                self.registers(|at, reg| {
                    *reg = u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
                });
                return Ok(());
            }
            let word = read(address).ok_or(PeError::Bounds)?;
            words.try_reserve(8).map_err(|_| PeError::Allocation)?;
            words.extend_from_slice(&word.to_le_bytes());
        }
    }
}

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
impl From<WpeFunction> for RuntimeFunction {
    fn from(f: WpeFunction) -> Self {
        Self {
            begin_address: f.begin,
            end_address: f.end,
            unwind_info_address: f.info,
        }
    }
}

pub fn lookup_runtime_function_index(pdata: &[u8], rva: u32) -> Option<(usize, RuntimeFunction)> {
    let mut f = WpeFunction::default();
    let mut index = 0;
    (safe::wpe_lookup(pdata, rva, &mut f, &mut index) == 0).then(|| (index, f.into()))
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
        let mut u = WpeUnwind::default();
        check(safe::wpe_unwind_info(image, unwind_rva, &mut u))?;
        let mut codes = alloc::vec![WpeCode::default(); u.codes];
        let mut scopes = alloc::vec![ffi::WpeScope::default(); u.scopes];
        let mut chain = WpeFunction::default();
        check(ffi::wpe_records(
            image,
            unwind_rva,
            &mut codes,
            &mut scopes,
            &mut chain,
        ))?;
        let unwind_codes = codes
            .into_iter()
            .map(|c| UnwindCode {
                code_offset: c.offset as u8,
                opcode: c.op as u8,
                info: c.info as u8,
                operand: c.value as u32,
            })
            .collect();
        Ok(Self {
            version: u.version as u8,
            flags: u.flags as u8,
            size_of_prolog: u.prolog as u8,
            count_of_codes: u.slots as u8,
            frame_register: u.reg as u8,
            frame_offset: u.offset as u8,
            unwind_codes,
            handler_rva: (u.flags & 3 != 0).then_some(u.handler as u32),
            handler_data_rva: (u.data != 0).then_some(u.data as u32),
            scopes: scopes
                .into_iter()
                .map(|s| ScopeRecord {
                    begin_address: s.begin as u32,
                    end_address: s.end as u32,
                    handler_address: s.handler as u32,
                    jump_target: s.jump as u32,
                })
                .collect(),
            chained: (u.flags == usize::from(UNW_FLAG_CHAININFO)).then(|| chain.into()),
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
    let f = WpeFunction {
        begin: func.begin_address,
        end: func.end_address,
        info: func.unwind_info_address,
    };
    let mut slots = [[0; 8]; 32];
    let mut step = WpeStep::default();
    ctx.advance(read_u64, |bytes, words, address| {
        ffi::wpe_unwind_sparse(
            image,
            module_base,
            f,
            bytes,
            words,
            slots.as_flattened_mut(),
            &mut step,
            address,
        )
    })?;
    Ok(UnwindStep {
        return_ip: step.ip,
        establisher_frame: step.frame,
        flags: step.flags as u8,
        in_prolog: step.prolog != 0,
        handler_rva: (step.flags & 3 != 0).then_some(step.handler as u32),
        handler_data_rva: (step.data != 0).then_some(step.data as u32),
        saved_int: core::array::from_fn(|i| u64::from_le_bytes(slots[i + 16])),
        saved_xmm: core::array::from_fn(|i| u64::from_le_bytes(slots[i])),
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
    let dir = WpeRange {
        at: pdata_rva as usize,
        size: pdata_size as usize,
    };
    ctx.advance(read_stack, |bytes, words, address| {
        ffi::wpe_walk_sparse(image, base, dir, bytes, words, address)
    })
    .ok()
}

/// Find the PE continuation for a nested search which just left a language
/// handler. The subsequent unwind must still be able to visit the same frame.
pub fn dispatch_parent<'a>(
    saved: &'a [Win64Context],
    rsp: u64,
    stack: &core::ops::Range<u64>,
) -> Option<&'a Win64Context> {
    for group in saved.rchunks(16) {
        let mut frames = [[0; 8]; 16];
        for (word, ctx) in frames.iter_mut().zip(group) {
            *word = ctx.rsp.to_le_bytes();
        }
        let mut index = 0;
        if ffi::wpe_parent_stack(
            frames[..group.len()].as_flattened(),
            rsp,
            stack.start,
            stack.end,
            &mut index,
        ) == 0
        {
            return group.get(index);
        }
    }
    None
}

#[test]
fn nested_search_skips_its_own_frame_and_preserves_the_cleanup_target() {
    let frame = |rsp| {
        let mut ctx = Win64Context::init();
        ctx.rsp = rsp;
        ctx
    };
    let saved = [frame(0xa000), frame(0x9000), frame(0x4000)];
    let stack = 0x2000..0xb000;
    let parent = |rsp| dispatch_parent(&saved, rsp, &stack).map(|ctx| ctx.rsp);
    assert_eq!(parent(0x4000), Some(0x9000));
    assert_eq!(parent(0x5000), Some(0x9000));
    assert_eq!(parent(0x9000), Some(0xa000));
    assert_eq!(parent(0xa000), None);
    assert_eq!(parent(0x1000), None);
}

#[test]
fn sparse_reads_are_ordered_and_failure_does_not_commit_registers() {
    let image = [1, 1, 1, 0, 1, 0x30];
    let f = RuntimeFunction {
        begin_address: 0,
        end_address: 8,
        unwind_info_address: 0,
    };
    let mut ctx = Win64Context::init();
    ctx.rip = 1;
    ctx.rsp = 0x8000;
    let reads = core::cell::RefCell::new(Vec::new());
    let result = virtual_unwind_step(&image, 0, &f, &mut ctx, &|at| {
        reads.borrow_mut().push(at);
        (at == 0x8000).then_some(7)
    });
    assert_eq!(result, Err(PeError::Bounds));
    assert_eq!(*reads.borrow(), [0x8000, 0x8008]);
    assert_eq!((ctx.rbx, ctx.rip, ctx.rsp), (0, 1, 0x8000));
}
