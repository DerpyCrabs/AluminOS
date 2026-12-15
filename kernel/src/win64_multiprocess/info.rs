//! Process data shared by Toolhelp, PSAPI and NT. All IDs refer to the current
//! Win64 launch group. Toolhelp cursors own their snapshot across process exit.
#![forbid(unsafe_code)]
use super::*;
use crate::win64_extended::{copy, cpu_count, cpu_mask, fail, get, kernel, put};

const SNAPSHOT_BASE: u64 = 0x5300_0000;
const SNAPSHOT_END: u64 = 0x5400_0000;
static NEXT: AtomicU64 = AtomicU64::new(SNAPSHOT_BASE);
static SNAPSHOTS: Mutex<BTreeMap<(u32, u64), Cursor>> = Mutex::new(BTreeMap::new());

struct Row {
    pid: u32,
    parent: u32,
    threads: u32,
    path: String,
}
struct Cursor {
    rows: Vec<Row>,
    index: usize,
}

fn rows() -> Vec<Row> {
    let Some((pid, _, path)) = rt::primary_image() else {
        return Vec::new();
    };
    let mut list = Vec::new();
    list.push(Row {
        pid,
        parent: 0,
        path,
        threads: 0,
    });
    {
        let state = PROCESSES.lock();
        for c in state
            .children
            .iter()
            .map(|c| &c.record)
            .filter(|c| !c.exited)
        {
            list.push(Row {
                pid: c.pid,
                parent: c.parent,
                path: c.exe_path.clone(),
                threads: 0,
            });
        }
    }
    for row in &mut list {
        row.threads = rt::live_threads(row.pid);
    }
    list
}

pub(super) fn reset() {
    SNAPSHOTS.lock().clear();
    NEXT.store(SNAPSHOT_BASE, Ordering::Release);
}

pub(crate) fn retire(pid: u32) {
    SNAPSHOTS.lock().retain(|&(owner, _), _| owner != pid);
}

pub(crate) fn valid(h: u64) -> bool {
    (SNAPSHOT_BASE..SNAPSHOT_END).contains(&h) && SNAPSHOTS.lock().contains_key(&(rt::pid(), h))
}

pub(crate) fn close(h: u64) -> Option<bool> {
    (SNAPSHOT_BASE..SNAPSHOT_END)
        .contains(&h)
        .then(|| SNAPSHOTS.lock().remove(&(rt::pid(), h)).is_some())
}

pub(crate) fn snapshot(flags: u32) -> u64 {
    if flags != 2 {
        fail(if flags == 0 { 87 } else { 50 });
        return u64::MAX;
    }
    kernel(|_| {
        let h = NEXT.fetch_add(4, Ordering::Relaxed);
        if h >= SNAPSHOT_END {
            fail(8);
            return u64::MAX;
        }
        let cursor = Cursor {
            rows: rows(),
            index: 0,
        };
        SNAPSHOTS.lock().insert((rt::pid(), h), cursor);
        h
    })
}

pub(crate) fn enumerate(buf: u64, size: u32, used: u64) -> u32 {
    if used == 0 || (size != 0 && buf == 0) {
        return fail(87);
    }
    kernel(|_| {
        let list = rows();
        let count = list.len().min((size / 4) as usize);
        for (i, r) in list.iter().take(count).enumerate() {
            put(buf + 4 * i as u64, r.pid);
        }
        put(used, count as u32 * 4);
        1
    })
}

pub(crate) fn next(h: u64, out: u64, first: bool, wide: bool) -> u32 {
    let len = if wide { 568 } else { 304 };
    if get::<u32>(out).unwrap_or(0) < len {
        return fail(24);
    }
    kernel(|_| {
        let mut snapshots = SNAPSHOTS.lock();
        let cursor = snapshots.get_mut(&(rt::pid(), h)).ok_or(6u32)?;
        if first {
            cursor.index = 0;
        }
        let row = cursor.rows.get(cursor.index).ok_or(18u32)?;
        // PROCESSENTRY32 on x64 aligns th32DefaultHeapID to eight bytes.
        let name = row.path.rsplit(['/', '\\']).next().unwrap_or("");
        let mut bytes = [0u8; 568];
        for (pos, value) in [
            (0, len),
            (8, row.pid),
            (28, row.threads),
            (32, row.parent),
            (36, 8),
        ] {
            bytes[pos..pos + 4].copy_from_slice(&value.to_le_bytes());
        }
        if wide {
            for (dst, unit) in bytes[44..]
                .chunks_exact_mut(2)
                .zip(name.encode_utf16().take(259))
            {
                dst.copy_from_slice(&unit.to_le_bytes());
            }
        } else {
            let n = name.len().min(259);
            bytes[44..44 + n].copy_from_slice(&name.as_bytes()[..n]);
        }
        cursor.index += 1;
        drop(snapshots);
        copy(out, &bytes[..len as usize]);
        Ok(1)
    })
    .unwrap_or_else(fail)
}

fn image(pid: u32) -> Option<(u64, u32, u32, String)> {
    if pid == primary_pid() {
        let (_, peb, path) = rt::primary_image()?;
        return Some((peb, 0, STILL_ACTIVE, path));
    }
    with_child(pid, |c| {
        (c.peb_va, c.parent, c.exit_code, c.exe_path.clone())
    })
}

fn path(handle: u64, module: u64, native: bool) -> Result<String, u32> {
    let required = if module == 0 {
        PROCESS_QUERY_LIMITED
    } else {
        0x410
    };
    let pid = process_target(handle, required)?;
    let raw = if module == 0 {
        image(pid).ok_or(6u32)?.3
    } else {
        rt::module_path(pid, module).ok_or(126u32)?
    };
    let path = crate::win64_runtime::to_win_path(&raw);
    if native {
        Ok(alloc::format!(
            r"\Device\HarddiskVolume1{}",
            path.strip_prefix("C:").ok_or(50u32)?
        ))
    } else {
        Ok(path)
    }
}

pub(crate) fn module_name(
    handle: u64,
    module: u64,
    dst: u64,
    size: u32,
    wide: bool,
    base: bool,
) -> u32 {
    if dst == 0 || size == 0 {
        return fail(87);
    }
    kernel(|_| {
        let full = path(handle, module, false)?;
        let name = if base {
            full.rsplit('\\').next().unwrap_or("")
        } else {
            &full
        };
        let cap = size as usize - 1;
        if wide {
            let units: Vec<_> = name.encode_utf16().take(cap).collect();
            copy(dst, &units);
            put(dst + units.len() as u64 * 2, 0u16);
            Ok(units.len() as u32)
        } else {
            let n = name.len().min(cap);
            copy(dst, &name.as_bytes()[..n]);
            put(dst + n as u64, 0u8);
            Ok(n as u32)
        }
    })
    .unwrap_or_else(fail)
}

pub(crate) fn image_name(
    handle: u64,
    flags: u32,
    dst: u64,
    cap: u32,
    wide: bool,
) -> Result<u32, u32> {
    if dst == 0 || flags > 1 {
        return Err(87);
    }
    kernel(|_| {
        let text = path(handle, 0, flags == 1)?;
        let n = if wide {
            crate::win64_extended::write_text(&text, dst, cap)
        } else {
            crate::win64_extended::write_ansi(&text, dst, cap)
        };
        if cap == 0 || n == 0 {
            Err(122)
        } else {
            Ok(n - 1)
        }
    })
}

pub(crate) fn query_image(handle: u64, flags: u32, dst: u64, size: u64, wide: bool) -> u32 {
    let Some(cap) = get::<u32>(size) else {
        return fail(87);
    };
    match image_name(handle, flags, dst, cap, wide) {
        Ok(n) => u32::from(put(size, n)),
        Err(code) => fail(code),
    }
}

pub(crate) fn nt_query(handle: u64, class: u32, out: u64, len: u32, returned: u64) -> u32 {
    kernel(|_| {
        let pid = match process_target(handle, PROCESS_QUERY_LIMITED) {
            Ok(pid) => pid,
            Err(5) => return 0xc0000022,
            _ => return 0xc0000008,
        };
        let Some((peb, parent, code, _)) = image(pid) else {
            return 0xc0000008;
        };
        let size = match class {
            0 => 48u32,
            26 => 8,
            _ => return 0xc0000003,
        };
        if returned != 0 {
            put(returned, size);
        }
        if len < size {
            return 0xc0000004;
        }
        if out == 0 {
            return 0xc0000005;
        }
        if class == 0 {
            put(
                out,
                [
                    u64::from(code),
                    peb,
                    cpu_mask(cpu_count()),
                    8,
                    u64::from(pid),
                    u64::from(parent),
                ],
            );
        } else {
            put(out, 0u64); // WoW64 is absent on a native x64 process.
        }
        0
    })
}
