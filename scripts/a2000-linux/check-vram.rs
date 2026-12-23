//! Guest-only CUDA Driver API memory diagnostic and optional PTX compute check.
//! All reported addresses are
//! device virtual addresses. Two different readbacks establish instability,
//! but cannot by themselves identify a faulty PCIe link or DRAM chip.
use std::ffi::c_void;
use std::process::ExitCode;
use std::time::{Duration, Instant};

const MIB: usize = 1 << 20;
const BLOCK: usize = 64 * MIB;
const RESERVE: usize = 512 * MIB;
const PATTERNS: [&str; 3] = ["address", "inverted", "checkerboard"];
type Context = *mut c_void;

#[link(name = "libcuda.so.1", kind = "dylib", modifiers = "+verbatim")]
unsafe extern "C" {
    fn cuInit(flags: u32) -> i32;
    fn cuDeviceGet(device: *mut i32, ordinal: i32) -> i32;
    fn cuDeviceGetName(name: *mut u8, len: i32, device: i32) -> i32;
    fn cuDeviceGetPCIBusId(id: *mut u8, len: i32, device: i32) -> i32;
    fn cuCtxCreate_v2(context: *mut Context, flags: u32, device: i32) -> i32;
    fn cuCtxSynchronize() -> i32;
    fn cuCtxDestroy_v2(context: Context) -> i32;
    fn cuMemGetInfo_v2(free: *mut usize, total: *mut usize) -> i32;
    fn cuMemAlloc_v2(va: *mut u64, bytes: usize) -> i32;
    fn cuMemFree_v2(va: u64) -> i32;
    fn cuMemcpyHtoD_v2(dst: u64, src: *const u64, bytes: usize) -> i32;
    fn cuMemcpyDtoH_v2(dst: *mut u64, src: u64, bytes: usize) -> i32;
    fn cuModuleLoadData(module: *mut *mut c_void, image: *const c_void) -> i32;
    fn cuModuleGetFunction(function: *mut *mut c_void, module: *mut c_void, name: *const u8)
        -> i32;
    fn cuLaunchKernel(
        function: *mut c_void,
        grid_x: u32,
        grid_y: u32,
        grid_z: u32,
        block_x: u32,
        block_y: u32,
        block_z: u32,
        shared_bytes: u32,
        stream: *mut c_void,
        params: *mut *mut c_void,
        extra: *mut *mut c_void,
    ) -> i32;
    fn cuModuleUnload(module: *mut c_void) -> i32;
}

macro_rules! cuda {
    ($function:ident($($arg:expr),*)) => {
        match $function($($arg),*) {
            0 => Ok(()),
            code => Err(format!("api={} code={code}", stringify!($function))),
        }
    };
}

fn blocks(free: usize) -> Result<usize, String> {
    let count = free.saturating_sub(RESERVE) / BLOCK;
    let tested = count * BLOCK;
    if tested < 3072 * MIB || tested < free - free / 5 {
        return Err(format!(
            "insufficient coverage free_bytes={free} target_bytes={tested}"
        ));
    }
    Ok(count)
}

fn fill(data: &mut [u64], va: u64, pattern: usize) {
    // All blocks stay live until the last pass. Use the full address so that
    // aliased pages at offsets beyond 4 GiB cannot pass a repeating data test.
    for (i, dst) in data.iter_mut().enumerate() {
        let index = (va >> 3) + i as u64;
        let mixed = index.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let tag = mixed ^ (mixed >> 32);
        *dst = match pattern {
            0 => tag,
            1 => !tag,
            _ if i % 16 == 0 => index,
            _ if i % 2 == 0 => 0xaaaa_aaaa_aaaa_aaaa,
            _ => 0x5555_5555_5555_5555,
        };
    }
}

#[derive(Default)]
struct Errors {
    mismatches: u64,
    unstable: u64,
}

impl Errors {
    fn compare(&mut self, pass: &str, va: u64, expected: &[u64], first: &[u64], second: &[u64]) {
        assert_eq!(expected.len(), first.len());
        assert_eq!(expected.len(), second.len());
        if first == expected && second == expected {
            return;
        }
        for (i, ((&want, &a), &b)) in expected.iter().zip(first).zip(second).enumerate() {
            if a == want && b == want {
                continue;
            }
            if self.mismatches < 16 {
                let offset = i * 8;
                println!("VRAM_MISMATCH pattern={pass} va={:#018x} block_va={va:#018x} offset={offset} expected={want:#018x} first={a:#018x} second={b:#018x} first_xor={:#018x} second_xor={:#018x} unstable_xor={:#018x}",
                    va + offset as u64, a ^ want, b ^ want, a ^ b);
            }
            self.mismatches += 1;
            self.unstable += u64::from(a != b);
        }
    }
}

const ELEMENTS: usize = 65_539;
const THREADS: usize = 256;
const GRID: usize = ELEMENTS.div_ceil(THREADS);
const WORDS: usize = GRID * THREADS;
const GUARD: u64 = 0xbad0_cafe_baad_f00d;

// Each lane reads its own word and a word from the opposite end of the
// input. The output is disjoint, and the final block has inactive lanes.
const PTX: &std::ffi::CStr = cr#"
.version 7.1
.target sm_86
.address_size 64

.visible .entry mirror_square(.param .u64 src, .param .u64 dst, .param .u32 count)
{
    .reg .pred %outside;
    .reg .u32 %r<7>;
    .reg .u64 %d<11>;
    mov.u32 %r0, %ctaid.x;
    mov.u32 %r1, %ntid.x;
    mov.u32 %r2, %tid.x;
    mad.lo.u32 %r3, %r0, %r1, %r2;
    ld.param.u32 %r4, [count];
    setp.ge.u32 %outside, %r3, %r4;
    @%outside ret;
    sub.u32 %r5, %r4, 1;
    sub.u32 %r6, %r5, %r3;
    ld.param.u64 %d0, [src];
    ld.param.u64 %d1, [dst];
    mul.wide.u32 %d2, %r3, 8;
    mul.wide.u32 %d3, %r6, 8;
    add.u64 %d4, %d0, %d2;
    add.u64 %d5, %d0, %d3;
    add.u64 %d6, %d1, %d2;
    ld.global.u64 %d7, [%d4];
    ld.global.u64 %d8, [%d5];
    mul.lo.u64 %d9, %d7, %d7;
    add.u64 %d10, %d9, %d8;
    st.global.u64 [%d6], %d10;
    ret;
}
"#;

fn verify_compute(input: &[u64], readback: &[u64]) -> Result<(), String> {
    if input.len() != WORDS || readback.len() != 2 * WORDS {
        return Err("invalid transfer size".into());
    }
    let (unchanged, output) = readback.split_at(WORDS);
    if input != unchanged {
        return Err("input was overwritten".into());
    }
    for (i, &got) in output.iter().enumerate() {
        let want = if i < ELEMENTS {
            input[i]
                .wrapping_mul(input[i])
                .wrapping_add(input[ELEMENTS - 1 - i])
        } else {
            GUARD
        };
        if got != want {
            return Err(format!("word={i} expected={want:#018x} got={got:#018x}"));
        }
    }
    Ok(())
}

fn compute() -> Result<(), String> {
    const BYTES: usize = 2 * WORDS * size_of::<u64>();
    let mut upload = vec![GUARD; 2 * WORDS];
    let mut readback = vec![0; 2 * WORDS];
    let mut module = std::ptr::null_mut();
    let mut function = std::ptr::null_mut();
    let mut src = 0;
    let mut count = ELEMENTS as u32;
    // SAFETY: The module and entry names are static NUL-terminated strings.
    // The CUDA parameter array points to the exact PTX parameter types. The
    // allocation spans two WORDS-sized regions and both host buffers have
    // that same total size. The context stays current through cleanup.
    unsafe {
        cuda!(cuModuleLoadData(&mut module, PTX.as_ptr().cast()))?;
        let mut allocated = false;
        let mut result = (|| -> Result<(), String> {
            cuda!(cuModuleGetFunction(
                &mut function,
                module,
                c"mirror_square".as_ptr().cast()
            ))?;
            println!("CUDA_STEP name=module");
            cuda!(cuMemAlloc_v2(&mut src, BYTES))?;
            allocated = true;
            let mut dst = src + (WORDS * size_of::<u64>()) as u64;
            fill(&mut upload[..ELEMENTS], src, 0);
            cuda!(cuMemcpyHtoD_v2(src, upload.as_ptr(), BYTES))?;
            println!("CUDA_STEP name=upload");
            let mut args = [
                std::ptr::from_mut(&mut src).cast(),
                std::ptr::from_mut(&mut dst).cast(),
                std::ptr::from_mut(&mut count).cast(),
            ];
            cuda!(cuLaunchKernel(
                function,
                GRID as u32,
                1,
                1,
                THREADS as u32,
                1,
                1,
                0,
                std::ptr::null_mut(),
                args.as_mut_ptr(),
                std::ptr::null_mut()
            ))?;
            println!("CUDA_STEP name=launch");
            cuda!(cuCtxSynchronize())?;
            println!("CUDA_STEP name=sync");
            cuda!(cuMemcpyDtoH_v2(readback.as_mut_ptr(), src, BYTES))?;
            println!("CUDA_STEP name=download");
            verify_compute(&upload[..WORDS], &readback)?;
            println!("CUDA_STEP name=verify");
            Ok(())
        })();
        if allocated {
            result = result.and(cuda!(cuMemFree_v2(src)));
        }
        result.and(cuda!(cuModuleUnload(module)))
    }
}

fn run(cuda_check: bool) -> Result<bool, String> {
    let start = Instant::now();
    let mut device = 0;
    let mut name = [0; 128];
    let mut pci = [0; 32];
    let mut ctx = std::ptr::null_mut();
    let (mut free, mut total) = (0, 0);
    let mut allocations = Vec::new();
    let mut errors = Errors::default();

    // SAFETY: All CUDA handles come from successful calls on this thread. The
    // three VRAM buffers and every VRAM test allocation are exactly BLOCK bytes.
    // The synchronous copies use disjoint, initialized storage and complete
    // before each CPU comparison. Release every handle even on a CUDA error.
    unsafe {
        cuda!(cuInit(0))?;
        if cuda_check {
            println!("CUDA_STEP name=init");
        }
        cuda!(cuDeviceGet(&mut device, 0))?;
        cuda!(cuDeviceGetName(
            name.as_mut_ptr(),
            name.len() as i32,
            device
        ))?;
        cuda!(cuDeviceGetPCIBusId(
            pci.as_mut_ptr(),
            pci.len() as i32,
            device
        ))?;
        let name = String::from_utf8_lossy(&name);
        println!(
            "{}_DEVICE device=0 pci={} name={}",
            if cuda_check { "CUDA" } else { "VRAM" },
            String::from_utf8_lossy(&pci).trim_end_matches('\0'),
            name.trim_end_matches('\0')
        );
        if !name.contains("RTX A2000") {
            return Err("unexpected device".into());
        }
        cuda!(cuCtxCreate_v2(&mut ctx, 0, device))?;
        if cuda_check {
            println!("CUDA_STEP name=context");
            compute().and(cuda!(cuCtxDestroy_v2(ctx)))?;
            println!("CUDA_STEP name=release");
            println!("CUDA_RESULT status=PASS device=0 kernel=mirror_square elements={ELEMENTS} guard_words={} mismatches=0", WORDS - ELEMENTS);
            return Ok(true);
        }
        let mut result = (|| -> Result<(), String> {
            cuda!(cuMemGetInfo_v2(&mut free, &mut total))?;
            let count = blocks(free)?;
            let bytes = count * BLOCK;
            println!("VRAM_PLAN total_bytes={total} free_bytes={free} block_bytes={BLOCK} blocks={count} target_bytes={bytes} reserved_bytes={}", free - bytes);
            for _ in 0..count {
                let mut va = 0;
                cuda!(cuMemAlloc_v2(&mut va, BLOCK))?;
                allocations.push(va);
            }
            let mut reference = vec![0u64; BLOCK / 8];
            let mut first = reference.clone();
            let mut second = reference.clone();
            for (p, pass) in PATTERNS.into_iter().enumerate() {
                let mut upload = Duration::ZERO;
                let mut download = Duration::ZERO;
                let mut check = Duration::ZERO;
                let before = errors.mismatches;
                let unstable = errors.unstable;
                // Write the entire allocation set before reading any block.
                for &va in &allocations {
                    fill(&mut reference, va, p);
                    let t = Instant::now();
                    cuda!(cuMemcpyHtoD_v2(va, reference.as_ptr(), BLOCK))?;
                    upload += t.elapsed();
                }
                let t = Instant::now();
                cuda!(cuCtxSynchronize())?;
                upload += t.elapsed();
                for &va in &allocations {
                    first.fill(0x3333_3333_3333_3333);
                    second.fill(0xcccc_cccc_cccc_cccc);
                    let t = Instant::now();
                    cuda!(cuMemcpyDtoH_v2(first.as_mut_ptr(), va, BLOCK))?;
                    cuda!(cuMemcpyDtoH_v2(second.as_mut_ptr(), va, BLOCK))?;
                    download += t.elapsed();
                    let t = Instant::now();
                    fill(&mut reference, va, p);
                    errors.compare(pass, va, &reference, &first, &second);
                    check += t.elapsed();
                }
                println!("VRAM_PATTERN pattern={pass} written_bytes={bytes} read_bytes={} write_ms={} read_ms={} check_ms={} mismatches={} unstable={}",
                    bytes * 2, upload.as_millis(), download.as_millis(), check.as_millis(),
                    errors.mismatches - before, errors.unstable - unstable);
            }
            Ok(())
        })();
        for &va in allocations.iter().rev() {
            result = result.and(cuda!(cuMemFree_v2(va)));
        }
        result.and(cuda!(cuCtxDestroy_v2(ctx)))?;
    }
    let bytes = allocations.len() * BLOCK;
    let ok = errors.mismatches == 0;
    println!("VRAM_RESULT status={} device=0 total_bytes={total} free_bytes={free} reserved_bytes={} tested_bytes={bytes} blocks={} patterns={} reads=2 mismatches={} unstable={} elapsed_ms={}",
        if ok { "PASS" } else { "FAIL" }, free - bytes, allocations.len(), PATTERNS.len(),
        errors.mismatches, errors.unstable, start.elapsed().as_millis());
    Ok(ok)
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let cuda_check = match (args.next(), args.next()) {
        (None, None) => false,
        (Some(arg), None) if arg == "--cuda" => true,
        _ => {
            eprintln!("usage: check-vram [--cuda]");
            return ExitCode::FAILURE;
        }
    };
    match run(cuda_check) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(message) => {
            eprintln!(
                "{}_ERROR {message}",
                if cuda_check { "CUDA" } else { "VRAM" }
            );
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_rejects_unchanged_or_truncated_downloads() {
        let input = vec![GUARD; WORDS];
        let output = vec![GUARD; 2 * WORDS];
        assert!(verify_compute(&input, &output).is_err());
        assert!(verify_compute(&input, &output[..2 * WORDS - 1]).is_err());
    }

    #[test]
    fn compute_checks_each_region_and_partial_last_block() {
        let mut input = vec![GUARD; WORDS];
        input[..ELEMENTS].fill(0);
        input[0] = 3;
        input[ELEMENTS / 2] = 5;
        input[ELEMENTS - 1] = u64::MAX;
        let mut result = input.clone();
        result.extend(vec![0; ELEMENTS]);
        result[WORDS] = 8;
        result[WORDS + ELEMENTS / 2] = 30;
        result[WORDS + ELEMENTS - 1] = 4;
        result.resize(2 * WORDS, GUARD);
        assert_eq!(WORDS - ELEMENTS, 253);
        verify_compute(&input, &result).unwrap();
        for offset in [
            0,
            WORDS - 1,
            WORDS,
            WORDS + ELEMENTS - 1,
            WORDS + ELEMENTS,
            2 * WORDS - 1,
        ] {
            result[offset] ^= 1;
            assert!(verify_compute(&input, &result).is_err());
            result[offset] ^= 1;
        }
    }

    #[test]
    fn coverage_and_reserve() {
        assert!(blocks(3000 * MIB).is_err());
        for free in [5867 * MIB, 12000 * MIB] {
            let bytes = blocks(free).unwrap() * BLOCK;
            assert!((RESERVE..RESERVE + BLOCK).contains(&(free - bytes)));
            assert!(bytes >= free * 4 / 5);
        }
    }

    #[test]
    fn unique_patterns_across_4gib() {
        let (mut a, mut b) = ([0; 128], [0; 128]);
        for p in 0..PATTERNS.len() {
            fill(&mut a, 0x1000, p);
            fill(&mut b, 0x1_0000_1000, p);
            assert_ne!(a, b);
        }
        fill(&mut a, 0x1000, 0);
        fill(&mut b, 0x1000, 1);
        assert!(a.iter().zip(b).all(|(&x, y)| x == !y));
    }

    #[test]
    fn count_bad_words_once_and_classify_unstable_reads() {
        let mut errors = Errors::default();
        let data = [1, 2, 3, 4];
        errors.compare("test", 0x8000, &data, &data, &data);
        assert_eq!(errors.mismatches, 0);
        errors.compare("test", 0x8000, &data, &[1, 3, 7, 4], &[1, 3, 3, 6]);
        assert_eq!((errors.mismatches, errors.unstable), (3, 2));
    }
}
