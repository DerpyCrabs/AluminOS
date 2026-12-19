//! Process data shared by Toolhelp, PSAPI and NT. All IDs refer to the current
//! Win64 launch group. Toolhelp cursors own their snapshot across process exit.
#![forbid(unsafe_code)]
use super::*;
use crate::win64_extended::{copy, cpu_count, cpu_mask, fail, get, kernel, put};

const SNAPSHOT_BASE: u64 = 0x5300_0000;
const SNAPSHOT_END: u64 = 0x5400_0000;
// The linked engine also hosts private personality sessions. Keep the
// launch group's membership as it was when each cursor was opened.
type Membership = BTreeMap<(u32, u64), Vec<u32>>;
static SNAPSHOTS: Mutex<Membership> = Mutex::new(BTreeMap::new());
fn members() -> Vec<u32> {
    let state = PROCESSES.lock();
    core::iter::once(state.primary_pid)
        .chain(
            state
                .children
                .iter()
                .filter(|c| !c.record.exited)
                .map(|c| c.record.pid),
        )
        .collect()
}
pub(super) fn reset() {
    SNAPSHOTS.lock().clear();
}
pub(crate) fn retire(pid: u32) {
    SNAPSHOTS.lock().retain(|&(owner, _), _| owner != pid);
}
pub(crate) fn valid(h: u64) -> bool {
    (SNAPSHOT_BASE..SNAPSHOT_END).contains(&h) && wps_handle_info(rt::pid(), h, 0).error == 0
}
pub(crate) fn close(h: u64) -> Option<bool> {
    (SNAPSHOT_BASE..SNAPSHOT_END).contains(&h).then(|| {
        let pid = rt::pid();
        SNAPSHOTS.lock().remove(&(pid, h));
        wps_close(pid, h).error == 0
    })
}
fn refresh() {
    if let Some((pid, peb, path)) = rt::primary_image() {
        wps_process_init(pid, 0, peb, u64::from(pid), false);
        wps_metadata_set(pid, 1, &[], path.as_bytes(), false);
    }
}
pub(crate) fn snapshot(flags: u32) -> u64 {
    kernel(|_| {
        refresh();
        let pid = rt::pid();
        let group = members();
        let r = wps_snapshot(pid, flags);
        if r.error != 0 {
            fail(r.error);
            return u64::MAX;
        }
        SNAPSHOTS.lock().insert((pid, r.value), group);
        r.value
    })
}

pub(crate) fn enumerate(buf: u64, size: u32, used: u64) -> u32 {
    if used == 0 || (size != 0 && buf == 0) {
        return fail(87);
    }
    kernel(|_| {
        let n = wps_enumerate(&mut []).extra as usize;
        let mut list = alloc::vec![0u32;n];
        let written = wps_enumerate(&mut list).value as usize;
        list.truncate(written);
        let group = members();
        list.retain(|pid| group.contains(pid));
        let count = list.len().min((size / 4) as usize);
        copy(buf, &list[..count]);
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
        let mut path = alloc::vec![0u8;1024];
        let pid = rt::pid();
        let snapshots = SNAPSHOTS.lock();
        let group = snapshots.get(&(pid, h)).ok_or(6u32)?;
        let mut restart = first;
        let row = loop {
            path.fill(0);
            let row = wps_snapshot_next(pid, h, restart, &mut path);
            restart = false;
            if row.error == 122 {
                path.resize(row.value as usize, 0);
                continue;
            }
            value(row)?;
            if group.contains(&(row.value as u32)) {
                break row;
            }
        };
        drop(snapshots);
        let n = path.iter().position(|&b| b == 0).unwrap_or(path.len());
        let name = core::str::from_utf8(&path[..n]).map_err(|_| 87u32)?;
        let mut bytes = [0u8; 568];
        for (pos, value) in [
            (0, len),
            (8, row.value as u32),
            (28, row.flags),
            (32, row.extra as u32),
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

        copy(out, &bytes[..len as usize]);
        Ok(1)
    })
    .unwrap_or_else(fail)
}

fn path(handle: u64, module: u64, native: bool, leaf: bool) -> Result<String, u32> {
    refresh();
    let pid = rt::pid();
    if module != 0 {
        let target = process_target(handle, 0x410)?;
        let raw = rt::module_path(target, module).ok_or(126u32)?;
        value(wps_metadata_set(
            target,
            5,
            &module.to_le_bytes(),
            raw.as_bytes(),
            false,
        ))?;
    }
    let mut bytes = alloc::vec![0;1024];
    let mut r = wps_image_path(pid, handle, module, native, leaf, &mut bytes);
    if r.error == 122 {
        bytes.resize(r.value.max(r.extra) as usize + 1, 0);
        r = wps_image_path(pid, handle, module, native, leaf, &mut bytes);
    }
    bytes.truncate(value(r)? as usize);
    String::from_utf8(bytes).map_err(|_| 87)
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
        let name = path(handle, module, false, base)?;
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
        let text = path(handle, 0, flags == 1, false)?;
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
        refresh();
        let mut data = [0u64; 6];
        let r = wps_nt_query(
            rt::pid(),
            handle,
            class,
            cpu_mask(cpu_count()),
            &mut data[..((len / 8) as usize).min(6)],
        );
        if r.value != 0 {
            put(returned, r.value as u32);
        }
        if r.error != 0 {
            return r.error;
        }
        if !copy(out, &data[..r.value as usize / 8]) {
            return 0xc0000005;
        }
        0
    })
}
