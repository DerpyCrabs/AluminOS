//! IP Helper and Winsock namespace queries share the network owner's snapshot.
//! Signal one-shot watches only after leaving the network owner's critical section.
use super::*;
use crate::win64_overlapped::{CANCELLED, Completion, WakeList};
use aluminos_win64::winsock::adapters;

struct Lookup {
    answers: Option<ResolvedBatch>,
    flags: u32,
    consumed: bool,
    generation: u64,
    watch: Option<Completion>,
}

static NEXT: AtomicU64 = AtomicU64::new(0x4e00_0000);
static GENERATION: AtomicU64 = AtomicU64::new(0);
static LOOKUPS: Mutex<BTreeMap<(u32, u64), Lookup>> = Mutex::new(BTreeMap::new());
static ADDRESS_WATCHES: Mutex<BTreeMap<(u32, u64), (u64, Completion)>> =
    Mutex::new(BTreeMap::new());

pub(super) fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

pub(super) fn changed() {
    GENERATION.fetch_add(1, Ordering::Release);
}

pub(super) fn retire_process(pid: u32) {
    LOOKUPS.lock().retain(|&(owner, _), _| owner != pid);
    ADDRESS_WATCHES.lock().retain(|&(owner, _), _| owner != pid);
}

pub(super) fn reset() {
    LOOKUPS.lock().clear();
    ADDRESS_WATCHES.lock().clear();
}

pub(super) fn flush() {
    let mut wake = WakeList::default();
    let mut lookups = LOOKUPS.lock();
    let generation = GENERATION.load(Ordering::Acquire);
    for lookup in lookups.values_mut() {
        if lookup.generation != generation
            && let Some(watch) = lookup.watch.take()
        {
            watch.finish(Ok(0), false, &mut wake);
            lookup.generation = generation;
        }
    }
    drop(lookups);
    let mut watches = ADDRESS_WATCHES.lock();
    while let Some(key) = watches
        .iter()
        .find_map(|(k, (g, _))| (*g < generation).then_some(*k))
    {
        if let Some((_, watch)) = watches.remove(&key) {
            watch.finish(Ok(0), false, &mut wake);
        }
    }
}

fn output(buffer: u64, size: u64, bytes: &[u8]) -> u32 {
    let Some(cap) = get::<u32>(size) else {
        return 87;
    };
    put(size, bytes.len() as u32);
    if buffer == 0 || (cap as usize) < bytes.len() {
        return 111;
    }
    if buffer.checked_add(bytes.len() as u64).is_none() || !copy(buffer, bytes) {
        return 87;
    }
    0
}

fn result(code: i32) -> i32 {
    set_last_error(code);
    if code == 0 { 0 } else { SOCKET_ERROR }
}

win64_fn! {
pub(crate) fn GetAdaptersInfo(buffer: u64, size: u64) -> u32 {
    if size == 0 {
        return 87;
    }
    kernel(|_| match adapter() {
        Some(a) => output(buffer, size, &adapters::adapter_info(a)),
        None => {
            put(size, 0u32);
            232
        }
    })
}

pub(crate) fn GetNetworkParams(buffer: u64, size: u64) -> u32 {
    kernel(|_| adapters::network_params(adapter(), buffer).map_or(87, |b| output(buffer, size, &b)))
}

pub(crate) fn NotifyAddrChange(handle: u64, over: u64) -> u32 {
    let generation = GENERATION.load(Ordering::Acquire);
    if over == 0 {
        if handle != 0 {
            return 87;
        }
        while generation == GENERATION.load(Ordering::Acquire) {
            if rt::is_process_exiting() {
                return CANCELLED;
            }
            let epoch = kernel(|_| socket_epoch_in_kernel());
            wait_for_socket_activity(epoch, 10_000_000);
        }
        return 0;
    }
    if handle == 0 {
        return 87;
    }
    kernel(|_| {
        let pid = rt::pid();
        let mut watches = ADDRESS_WATCHES.lock();
        if watches.contains_key(&(pid, over)) {
            return 87;
        }
        let Ok(watch) = Completion::begin(pid, 0, 0, over) else {
            return 87;
        };
        put(handle, get::<u64>(over + 24).unwrap_or(0) & !1);
        if generation != GENERATION.load(Ordering::Acquire) {
            drop(watches);
            watch.finish(Ok(0), false, &mut WakeList::default());
        } else {
            watches.insert((pid, over), (generation, watch));
        }
        997
    })
}

pub(crate) fn CancelIPChangeNotify(over: u64) -> i32 {
    let ok = kernel(|_| {
        let removed = ADDRESS_WATCHES.lock().remove(&(rt::pid(), over));
        if let Some((_, watch)) = removed {
            watch.finish(Err(CANCELLED), false, &mut WakeList::default());
            true
        } else {
            false
        }
    });
    if !ok {
        set_last_error(1168)
    }
    i32::from(ok)
}

pub(crate) fn WSALookupServiceBeginW(query: u64, flags: u32, out: u64) -> i32 {
    if out == 0 || query.checked_add(120).is_none() || get::<u32>(query).unwrap_or(0) < 120 {
        return fail_i32(WSAEFAULT);
    }
    let ns = get::<u32>(query + 40).unwrap_or(0);
    let name = get::<u64>(query + 8).unwrap_or(0);
    // NS_ALL can select the NLA provider by service class alone.
    let class = get::<u64>(query + 16).unwrap_or(0);
    const NLA: [u8; 16] = [
        0x15, 0xe5, 0x37, 0x00, 0xc9, 0xb5, 0x43, 0x4a,
        0xba, 0xda, 0x8b, 0x48, 0xa8, 0x7a, 0xd2, 0x39,
    ];
    let answers = match ns {
        0 if get::<[u8; 16]>(class) == Some(NLA) => None,
        15 => None,
        0 | 12 if name != 0 => match resolve_host_ipv4_batch(name, true, false) {
            Ok(batch) => Some(batch),
            Err(e) => return fail_i32(e),
        },
        _ => return fail_i32(WSATYPE_NOT_FOUND),
    };
    kernel(|_| {
        let handle = NEXT.fetch_add(1, Ordering::Relaxed);
        LOOKUPS.lock().insert(
            (rt::pid(), handle),
            Lookup {
                answers,
                flags,
                consumed: false,
                generation: GENERATION.load(Ordering::Acquire),
                watch: None,
            },
        );
        put(out, handle);
    });
    result(0)
}

pub(crate) fn WSALookupServiceNextW(handle: u64, flags: u32, size: u64, buffer: u64) -> i32 {
    result(kernel(|_| {
        let mut table = LOOKUPS.lock();
        let Some(q) = table.get_mut(&(rt::pid(), handle)) else {
            return 6;
        };
        if q.consumed {
            return 10110;
        }
        let Some(cap) = get::<u32>(size) else {
            return WSAEFAULT;
        };
        let fields = flags | q.flags;
        let bytes = if let Some(batch) = &q.answers {
            adapters::lookup_result(
                buffer,
                batch.canon_str(),
                &batch.v4[..batch.count],
                false,
                fields,
            )
        } else if let Some(a) = adapter() {
            adapters::lookup_result(buffer, "eth0", &[a.ip], true, fields)
        } else {
            return 10110;
        };
        let Some(bytes) = bytes else { return WSAEFAULT };
        put(size, bytes.len() as u32);
        if (cap as usize) < bytes.len() || !copy(buffer, &bytes) {
            return WSAEFAULT;
        }
        q.consumed = true;
        0
    }))
}

pub(crate) fn WSANSPIoctl(
    handle: u64,
    code: u32,
    _input: u64,
    _in_len: u32,
    _output: u64,
    _out_len: u32,
    written: u64,
    completion: u64,
) -> i32 {
    if code != 0x8800_0019 || get::<u32>(completion) != Some(2) {
        return fail_i32(WSAEOPNOTSUPP);
    }
    result(kernel(|_| {
        let mut wake = WakeList::default();
        let mut table = LOOKUPS.lock();
        let Some(q) = table.get_mut(&(rt::pid(), handle)) else {
            return 6;
        };
        if q.answers.is_some() || q.watch.is_some() {
            return WSAEINVAL;
        }
        let Some(over) = get::<u64>(completion.wrapping_add(8)) else {
            return WSAEFAULT;
        };
        let Ok(watch) = Completion::begin(rt::pid(), handle, 0, over) else {
            return WSAEINVAL;
        };
        put(written, 0u32);
        let generation = GENERATION.load(Ordering::Acquire);
        if generation != q.generation {
            q.generation = generation;
            watch.finish(Ok(0), false, &mut wake);
        } else {
            q.watch = Some(watch)
        }
        997
    }))
}

pub(crate) fn WSALookupServiceEnd(handle: u64) -> i32 {
    result(kernel(|_| {
        let removed = LOOKUPS.lock().remove(&(rt::pid(), handle));
        let Some(q) = removed else { return 6 };
        if let Some(watch) = q.watch {
            watch.finish(Err(CANCELLED), false, &mut WakeList::default())
        }
        0
    }))
}
}
