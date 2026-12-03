use crate::arch::vmx::{BLOCK_MMIO, CONSOLE_MMIO, run_linux_guest};
use crate::{
    arch::vmx::{VMX_ARCH_SUPPORTED, probe_vmx_capabilities, read_feature_control, run_v0_guest},
    frame_owner::Frames,
    thread_runtime::{ClockIrq, PageStack, ProbeTls},
};
use alloc::{boxed::Box, collections::VecDeque, string::String};
use aluminos_hypervisor::boot;
use aluminos_hypervisor::ept::{EptEntry, EptMemoryType, EptPermissions, EptPointer};
use aluminos_scheduler::{Exit, JoinHandle, Scheduler, Task};
use core::sync::atomic::{AtomicU8, Ordering};

// Idle, queued and running. Only the chosen dispatcher touches the handle.
static STATE: AtomicU8 = AtomicU8::new(0);
static HANDLE: spin::Mutex<Option<JoinHandle>> = spin::Mutex::new(None);
type Home = Scheduler<'static, ClockIrq<'static>>;

type Images = (String, Option<String>, Option<String>);
// Independent cursors let a guest consume either console without blocking the other.
static INPUT: spin::Mutex<[VecDeque<u8>; 2]> = spin::Mutex::new([VecDeque::new(), VecDeque::new()]);

#[allow(dead_code)]
pub(crate) fn push_console_input(bytes: &[u8]) {
    let mut queues = INPUT.lock();
    if STATE.load(Ordering::Acquire) == 2 {
        for queue in queues.iter_mut() {
            queue.extend(bytes.iter().copied().take(4096 - queue.len()));
        }
    }
}

fn receive_input(virtio: bool, out: &mut [u8]) -> usize {
    let Some(mut queues) = INPUT.try_lock() else {
        return 0;
    };
    let queue = &mut queues[usize::from(virtio)];
    let count = out.len().min(queue.len());
    for (dst, byte) in out.iter_mut().zip(queue.drain(..count)) {
        *dst = byte;
    }
    count
}
static IMAGES: spin::Mutex<Option<Images>> = spin::Mutex::new(None);

fn image_paths(arguments: &[u8]) -> Option<Images> {
    let mut args = arguments
        .strip_suffix(&[0])
        .unwrap_or(arguments)
        .split(|&b| b == 0);
    let path = |bytes| {
        core::str::from_utf8(bytes)
            .ok()
            .filter(|s| s.starts_with('/'))
            .map(String::from)
    };
    let kernel = path(args.next()?)?;
    let initrd = match args.next() {
        None | Some(b"none") => None,
        Some(bytes) => Some(path(bytes)?),
    };
    let disk = match args.next() {
        Some(bytes) => Some(path(bytes)?),
        None => None,
    };
    args.next().is_none().then_some((kernel, initrd, disk))
}

const COOKIE: u64 = 0x414c_554d_3030_3031;
const PAGE: usize = 4096;

fn log(message: core::fmt::Arguments<'_>) {
    crate::application_runtime::record(format_args!("linux-vm-v0 {message}"));
    crate::application_runtime::output(
        alloc::format!("AluminOS: linux-vm-v0 {message}\n").as_bytes(),
    );
}

fn home() -> usize {
    usize::from(crate::browser_smp::homes().cpu_count() > 1)
}

fn put(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

pub(crate) fn launch(arguments: &[u8]) -> bool {
    let images = if arguments.is_empty() {
        None
    } else {
        let Some(paths) = image_paths(arguments) else {
            return false;
        };
        Some(paths)
    };
    if !VMX_ARCH_SUPPORTED {
        if images.is_some() {
            crate::application_runtime::log_line(format_args!(
                "linux-vm-v1 unsupported arch=non-vmx"
            ));
        } else {
            log(format_args!("unsupported arch=non-vmx"));
        }
        return true;
    }
    if !crate::browser_smp::admitted() {
        return false;
    }
    if STATE
        .compare_exchange(0, 3, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return false;
    }
    for queue in INPUT.lock().iter_mut() {
        queue.clear();
    }
    *IMAGES.lock() = images;
    STATE.store(1, Ordering::Release);
    crate::browser_smp::notify_home(home());
    true
}

pub(crate) fn spawn_pending_on_home(scheduler: &'static Home, frames: &'static Frames) {
    if !VMX_ARCH_SUPPORTED
        || STATE.load(Ordering::Acquire) != 1
        || scheduler.target().cpu() != Some(home())
    {
        return;
    }
    STATE.store(2, Ordering::Release);
    let images = IMAGES.lock().take();
    let v1 = images.is_some();
    let handle = (|| {
        let stack = PageStack::allocate(frames, 16).ok()?;
        let tls = ProbeTls::allocate(frames, home()).ok()?;
        scheduler
            .spawn(
                Box::new(stack),
                Box::new(tls),
                Task::new(move |_| {
                    if let Some(paths) = &images {
                        if let Err(error) = run_linux(frames, paths) {
                            crate::application_runtime::log_line(format_args!(
                                "linux-vm-v1 FAIL {error}"
                            ));
                        }
                    } else {
                        run(frames);
                    }
                    Exit(0)
                }),
            )
            .ok()
    })();
    if handle.is_none() {
        if v1 {
            crate::application_runtime::log_line(format_args!(
                "linux-vm-v1 FAIL worker allocation"
            ));
        } else {
            log(format_args!("FAIL worker allocation"));
        }
        STATE.store(0, Ordering::Release);
    } else {
        *HANDLE.lock() = handle;
    }
}

pub(crate) fn reap_finished_on_home(scheduler: &'static Home) {
    if !VMX_ARCH_SUPPORTED
        || STATE.load(Ordering::Acquire) != 2
        || scheduler.target().cpu() != Some(home())
    {
        return;
    }
    let mut slot = HANDLE.lock();
    if slot
        .as_mut()
        .is_some_and(|handle| matches!(scheduler.try_join(handle), Ok(Some(_))))
    {
        *slot = None;
        STATE.store(0, Ordering::Release);
    }
}

fn run(frames: &Frames) {
    let caps = match probe_vmx_capabilities() {
        Ok(caps) => caps,
        Err(error) => {
            log(format_args!("unsupported reason={error:?}"));
            return;
        }
    };
    let policy = read_feature_control();
    log(format_args!(
        "revision_id={:#x} ept_caps={:#x} feature_control={policy:#x} {caps:?}",
        caps.revision_id, caps.ept_vpid_cap
    ));
    let Ok(mut pages) = frames.allocate(11, 1) else {
        log(format_args!("FAIL page allocation"));
        return;
    };
    let base = pages.range().start().get();
    if caps.requires_low_4g && base + 2 * PAGE as u64 > 1 << 32 {
        log(format_args!("FAIL VMX region above 4GiB"));
        return;
    }
    let bytes = pages.as_bytes_mut();
    bytes.fill(0);
    for offset in [0, PAGE] {
        bytes[offset..offset + 4].copy_from_slice(&caps.revision_id.to_le_bytes());
    }
    let phys = |index: usize| base + (index * PAGE) as u64;
    let Ok(eptp) = EptPointer::new(phys(2)) else {
        log(format_args!("FAIL EPT root address"));
        return;
    };
    for index in 2..5 {
        let Ok(entry) = EptEntry::table(phys(index + 1)) else {
            log(format_args!("FAIL EPT table address"));
            return;
        };
        put(bytes, index * PAGE, entry.0);
    }
    // GPA pages 1..5 are code/stack and four private guest paging structures.
    for gpn in 1..=5 {
        let Ok(entry) = EptEntry::leaf(
            phys(5 + gpn),
            false,
            EptPermissions {
                read: true,
                write: true,
                execute: gpn == 1,
            },
            EptMemoryType::WriteBack,
        ) else {
            log(format_args!("FAIL EPT leaf address"));
            return;
        };
        put(bytes, 5 * PAGE + 8 * gpn, entry.0);
    }
    for gpn in 2..5 {
        put(bytes, (5 + gpn) * PAGE, ((gpn + 1) * PAGE) as u64 | 3);
    }
    put(bytes, 10 * PAGE + 8, 0x1003);
    bytes[6 * PAGE..6 * PAGE + 14].copy_from_slice(&[
        0x48, 0xb8, 0x31, 0x30, 0x30, 0x30, 0x4d, 0x55, 0x4c, 0x41, 0x0f, 0x01, 0xc1, 0xf4,
    ]);
    let result =
        crate::arch::runtime::with_local_interrupts_masked(|| run_v0_guest(&caps, base, eptp.0));
    drop(pages);
    match result {
        Ok((18, COOKIE)) => log(format_args!("PASS exit_reason=18 rax={COOKIE:#018x}")),
        Ok((reason, rax)) => log(format_args!("FAIL exit_reason={reason} rax={rax:#018x}")),
        Err((error, detail)) => log(format_args!(
            "FAIL reason={error:?} vm_instruction_error={detail:?}"
        )),
    }
}

fn run_linux(frames: &Frames, (kernel, initrd, disk): &Images) -> Result<(), String> {
    const RAM: usize = 128 << 20;
    let caps = probe_vmx_capabilities().map_err(|e| alloc::format!("VMX {e:?}"))?;
    let read = |path: &str| {
        crate::win64_runtime::read_ext4_file_opt(path)
            .ok_or_else(|| alloc::format!("ext4 read {path}"))
    };
    let image = read(kernel)?;
    let initrd_bytes = initrd.as_deref().map(read).transpose()?;
    let mut disk_bytes = disk.as_deref().map(read).transpose()?;
    if disk_bytes
        .as_ref()
        .is_some_and(|b| b.is_empty() || b.len() % 512 != 0)
    {
        return Err("disk image must contain whole 512-byte sectors".into());
    }
    let info = boot::parse_bzimage_header(&image).map_err(|e| alloc::format!("bzImage {e:?}"))?;
    let field = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().unwrap());
    let load = if info.relocatable_kernel {
        info.kernel_alignment.max(1 << 20)
    } else {
        field(0x214)
    };
    let rd = initrd_bytes
        .as_deref()
        .map(|bytes| {
            let top = (u64::from(field(0x22c)) + 1).min(RAM as u64);
            top.checked_sub(bytes.len() as u64)
                .map(|p| ((p as u32) & !4095, bytes))
                .ok_or("initrd too large")
        })
        .transpose()?;
    let mut ram = frames
        .allocate((RAM / PAGE) as u64, 512)
        .map_err(|_| "contiguous guest RAM")?;
    let hpa = ram.range().start().get();
    let memory = ram.as_bytes_mut();
    // Frames::allocate zeroes the entire lease before exposing it.
    let mut cmdline = alloc::format!(
        "{} noapic nolapic nosmp nomce virtio_mmio.device=4K@{CONSOLE_MMIO:#x}:5",
        boot::CMDLINE
    );
    if disk_bytes.is_some() {
        cmdline.push_str(&alloc::format!(" virtio_mmio.device=4K@{BLOCK_MMIO:#x}:6"));
        if initrd.is_none() {
            cmdline.push_str(" root=/dev/vda rw");
        }
    }
    let entry = boot::load_linux(memory, RAM as u64, &image, load, &cmdline, rd)
        .map_err(|e| alloc::format!("boot layout {e:?}"))?;
    drop(image);
    drop(initrd_bytes);
    let mut control = frames.allocate(5, 1).map_err(|_| "VMX control pages")?;
    let base = control.range().start().get();
    if caps.requires_low_4g && base + 8192 > 1 << 32 {
        return Err("VMX region above 4GiB".into());
    }
    let bytes = control.as_bytes_mut();
    bytes.fill(0);
    for at in [0, PAGE] {
        bytes[at..at + 4].copy_from_slice(&caps.revision_id.to_le_bytes());
    }
    let table = |page: usize| base + (page * PAGE) as u64;
    let eptp = EptPointer::new(table(2)).map_err(|_| "EPT root")?;
    for page in [2, 3] {
        put(
            bytes,
            page * PAGE,
            EptEntry::table(table(page + 1)).map_err(|_| "EPT table")?.0,
        );
    }
    for i in 0..RAM >> 21 {
        let leaf = EptEntry::leaf(
            hpa + ((i as u64) << 21),
            true,
            EptPermissions {
                read: true,
                write: true,
                execute: true,
            },
            EptMemoryType::WriteBack,
        )
        .map_err(|_| "EPT guest RAM")?;
        put(bytes, 4 * PAGE + i * 8, leaf.0);
    }
    let serial = |line: &[u8]| {
        crate::application_runtime::log_line(format_args!(
            "linux-vm-v1 serial {}",
            String::from_utf8_lossy(line)
        ))
    };
    let stop = run_linux_guest(
        &caps,
        base,
        eptp.0,
        &entry,
        memory,
        disk_bytes.as_deref_mut(),
        serial,
        receive_input,
    )
    .map_err(|e| alloc::format!("VMX {e:?}"))?;
    crate::application_runtime::log_line(format_args!("linux-vm-v1 stop={stop:?}"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linux_image_argv() {
        assert_eq!(
            image_paths(b"/native/linux/bzImage\0/init rd\0"),
            Some((
                "/native/linux/bzImage".into(),
                Some("/init rd".into()),
                None
            ))
        );
        assert_eq!(
            image_paths(b"/kernel\0none\0/disk"),
            Some(("/kernel".into(), None, Some("/disk".into())))
        );
        assert_eq!(
            image_paths(b"/kernel\0/rd\0/disk"),
            Some(("/kernel".into(), Some("/rd".into()), Some("/disk".into())))
        );
        for bad in [
            &b"relative"[..],
            b"/kernel\0\0",
            b"/kernel\0/rd\0/disk\0/extra",
        ] {
            assert!(image_paths(bad).is_none());
        }
    }
}
