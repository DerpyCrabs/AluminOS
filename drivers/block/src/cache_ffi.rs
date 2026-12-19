#![allow(unsafe_code)]
mod ffi {
    include!(concat!(env!("OUT_DIR"), "/block_cache_ffi.rs"));
}

use crate::{BlockDevice, Completion, DmaPageSpan, Error, IoClass, ReadBuffer, SECTOR_BYTES};
use alloc::vec::Vec;
use ffi::{BcBuffer, BcHost, BcIo, BcLimits, BcStats};

// Operation numbers and status codes follow block_cache/io.derp.
const READ: u32 = 1;
const WRITE: u32 = 2;
const FLUSH: u32 = 3;
const DIRECT: u32 = 4;
const FUA: u32 = 5;
const POLL: u32 = 6;
const WAIT: u32 = 7;
const ACTIVATE: u32 = 8;
const CLASS: u32 = 9;
const BEGIN: u32 = 10;
const COMMIT: u32 = 11;
const ALLOCATE: u32 = 12;
const SHARE: u32 = 13;
const RELEASE: u32 = 14;
const DMA_ALLOC: u32 = 15;
const DMA_DROP: u32 = 16;
const INVALID: u32 = 8;

fn status(code: u32) -> Result<(), Error> {
    Err(match code {
        0 => return Ok(()),
        1 => Error::Bounds,
        2 => Error::Busy,
        3 => Error::ReadOnly,
        4 => Error::Device,
        5 => Error::Timeout,
        6 => Error::Unsupported,
        7 => Error::Resources,
        _ => panic!("invalid block cache status {code}"),
    })
}

// Tokens are one-based indices. Moving a descriptor never moves its payload.
// Vacant slots form a free list so releasing a token needs no allocation.
enum Slot {
    Free(usize),
    Buffer(ReadBuffer),
    Dma(DmaPageSpan),
}

#[derive(Default)]
struct Tokens {
    slots: Vec<Slot>,
    free: usize,
}

impl Tokens {
    fn reserve(&mut self) -> Result<(), Error> {
        if self.free == 0 {
            self.slots.try_reserve(1).map_err(|_| Error::Resources)?;
        }
        Ok(())
    }

    fn insert(&mut self, slot: Slot) -> Result<usize, Error> {
        let index = self.free;
        if index == 0 {
            self.reserve()?;
            self.slots.push(slot);
            return Ok(self.slots.len());
        }
        let entry = &mut self.slots[index - 1];
        let Slot::Free(next) = *entry else {
            unreachable!()
        };
        self.free = next;
        *entry = slot;
        Ok(index)
    }

    fn take(&mut self, token: usize) -> Slot {
        let slot = core::mem::replace(&mut self.slots[token - 1], Slot::Free(self.free));
        assert!(!matches!(slot, Slot::Free(_)));
        self.free = token;
        slot
    }

    fn buffer(&mut self, token: usize) -> &mut ReadBuffer {
        let Slot::Buffer(data) = &mut self.slots[token - 1] else {
            unreachable!()
        };
        data
    }

    fn retain(&mut self, data: ReadBuffer) -> Result<BcBuffer, Error> {
        Ok(BcBuffer {
            data: data.as_ptr() as usize,
            len: data.len(),
            capacity: data.capacity(),
            pages: data.is_page_backed(),
            token: self.insert(Slot::Buffer(data))?,
        })
    }

    fn allocate(&mut self, sectors: u32) -> Result<BcBuffer, Error> {
        let len = sectors as usize * SECTOR_BYTES;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).map_err(|_| Error::Resources)?;
        bytes.resize(len, 0);
        // Only ALLOCATE grants write access, until the first share or handoff.
        Ok(BcBuffer {
            data: bytes.as_mut_ptr() as usize,
            len,
            capacity: bytes.capacity(),
            token: self.insert(Slot::Buffer(bytes.into()))?,
            pages: false,
        })
    }
}

struct HostState<D> {
    device: D,
    alloc: Option<fn(u32) -> Option<DmaPageSpan>>,
    tokens: Tokens,
}

impl<D: BlockDevice> HostState<D> {
    fn dispatch(&mut self, q: BcIo) -> Result<BcIo, Error> {
        let mut reply = BcIo::default();
        let d = &mut self.device;
        let tokens = &mut self.tokens;
        let token = q.buf.token;
        match q.op {
            READ => d.try_read(q.sector, q.sectors)?,
            WRITE => d.try_write_buffer(q.sector, tokens.buffer(token).clone())?,
            FLUSH => d.try_flush()?,
            DIRECT => {
                let Slot::Dma(span) = tokens.take(token) else {
                    unreachable!()
                };
                d.try_read_into(q.sector, span)?;
            }
            FUA => d.try_write_fua(q.sector, tokens.buffer(token))?,
            POLL => {
                // Reserve before consuming a completion, including under memory pressure.
                tokens.reserve()?;
                match d.poll()? {
                    None => {}
                    Some(Completion::Read { sector, data }) => {
                        reply.op = READ;
                        reply.sector = sector;
                        reply.buf = tokens.retain(data)?;
                    }
                    Some(Completion::Write { sector, sectors }) => {
                        reply.op = WRITE;
                        reply.sector = sector;
                        reply.sectors = sectors;
                    }
                    Some(Completion::Flush) => reply.op = FLUSH,
                }
            }
            WAIT => reply.sectors = d.prepare_wait()? as u32,
            ACTIVATE => d.activate_interrupts()?,
            CLASS => d.set_io_class(match q.class {
                0 => IoClass::Demand,
                1 => IoClass::Sync,
                2 => IoClass::Async,
                3 => IoClass::Speculative,
                _ => return Err(Error::Device),
            }),
            BEGIN => d.begin_submit_batch(),
            COMMIT => d.commit_submissions()?,
            ALLOCATE => reply.buf = tokens.allocate(q.sectors)?,
            SHARE => {
                let start = q.sector as usize * SECTOR_BYTES;
                let data = tokens
                    .buffer(token)
                    .slice(start..start + q.sectors as usize * SECTOR_BYTES)?;
                reply.buf = tokens.retain(data)?;
            }
            RELEASE | DMA_DROP => drop(tokens.take(token)),
            DMA_ALLOC => {
                if let Some(span) = self.alloc.and_then(|f| f(q.sectors)) {
                    reply.buf.token = tokens.insert(Slot::Dma(span))?;
                }
            }
            _ => return Err(Error::Device),
        }
        Ok(reply)
    }
}

pub(crate) struct Owner<D> {
    id: usize,
    // One element from open through close. Vec moves its header without
    // retagging the allocation behind the registered callback pointer.
    host: Vec<HostState<D>>,
}

impl<D: BlockDevice> Owner<D> {
    pub(crate) fn open(device: D, dirty: usize, clean: usize) -> Result<Self, D> {
        extern "C" fn limits<D: BlockDevice>(ctx: usize) -> BcLimits {
            // SAFETY: open registers this function with its own stable HostState<D>.
            let d = unsafe { &(*(ctx as *const HostState<D>)).device };
            let geometry = d.geometry();
            BcLimits {
                sectors: geometry.sectors,
                read_only: geometry.read_only,
                depth: d.queue_depth(),
                read_depth: d.read_queue_depth(),
                transfer: d.max_transfer_sectors(),
                flush: d.supports_flush(),
                fua: d.supports_fua(),
                direct: d.supports_direct_read(),
            }
        }

        extern "C" fn call<D: BlockDevice>(ctx: usize, req: *const BcIo) -> BcIo {
            // SAFETY: each call is synchronous and exclusive. The request remains
            // live through this call and only the descriptor is copied.
            let (host, q) = unsafe { (&mut *(ctx as *mut HostState<D>), *req) };
            host.dispatch(q).unwrap_or_else(|e| BcIo {
                status: e as u32 + 1,
                ..BcIo::default()
            })
        }

        let mut host = Vec::new();
        if host.try_reserve_exact(1).is_err() {
            return Err(device);
        }
        host.push(HostState {
            device,
            alloc: None,
            tokens: Tokens::default(),
        });
        let callbacks = BcHost {
            ctx: host.as_mut_ptr() as usize,
            limits: Some(limits::<D>),
            call: Some(call::<D>),
        };
        // SAFETY: the owner keeps the allocation at this address until close.
        // Only operations with exclusive access can invoke device callbacks.
        let id = unsafe { ffi::bc_open(callbacks, dirty, clean) };
        if id == 0 {
            return Err(host.pop().unwrap().device);
        }
        Ok(Self { id, host })
    }

    fn host_mut(&mut self) -> &mut HostState<D> {
        // SAFETY: use the same pointer as the callbacks, between calls only.
        // The element is removed only after DerpL releases the registration.
        unsafe { &mut *self.host.as_mut_ptr() }
    }

    pub(crate) fn device(&self) -> &D {
        &self.host[0].device
    }

    pub(crate) fn set_allocator(&mut self, alloc: fn(u32) -> Option<DmaPageSpan>) {
        self.host_mut().alloc = Some(alloc);
    }

    pub(crate) fn close(mut self) -> Result<D, Self> {
        if ffi::bc_close(self.id, false) != 0 {
            return Err(self);
        }
        Ok(self.host.pop().unwrap().device)
    }

    pub(crate) fn stats(&self) -> BcStats {
        // Concurrent shared queries can briefly hold the registry slot.
        loop {
            let stats = ffi::bc_stats(self.id);
            if stats.failure != INVALID {
                return stats;
            }
            core::hint::spin_loop();
        }
    }

    fn submit(&mut self, req: BcIo) -> Result<(), Error> {
        let result = status(ffi::bc_submit(self.id, req));
        // A rejected request leaves any supplied token with the caller.
        if result.is_err() && req.buf.token != 0 {
            drop(self.host_mut().tokens.take(req.buf.token));
        }
        result
    }

    pub(crate) fn read(&mut self, sector: u64, sectors: u32) -> Result<(), Error> {
        self.submit(BcIo {
            op: READ,
            sector,
            sectors,
            ..BcIo::default()
        })
    }

    pub(crate) fn read_into(&mut self, sector: u64, span: DmaPageSpan) -> Result<(), Error> {
        let sectors = span.sectors();
        let token = self.host_mut().tokens.insert(Slot::Dma(span))?;
        self.submit(BcIo {
            op: DIRECT,
            sector,
            sectors,
            buf: BcBuffer {
                token,
                ..BcBuffer::default()
            },
            ..BcIo::default()
        })
    }

    pub(crate) fn write(&mut self, sector: u64, data: &[u8], fua: bool) -> Result<(), Error> {
        self.submit(BcIo {
            op: if fua { FUA } else { WRITE },
            sector,
            buf: BcBuffer {
                data: data.as_ptr() as usize,
                len: data.len(),
                ..BcBuffer::default()
            },
            ..BcIo::default()
        })
    }

    pub(crate) fn write_buffer(&mut self, sector: u64, data: ReadBuffer) -> Result<(), Error> {
        let buf = self.host_mut().tokens.retain(data)?;
        self.submit(BcIo {
            op: WRITE,
            sector,
            buf,
            ..BcIo::default()
        })
    }

    pub(crate) fn flush(&mut self) -> Result<(), Error> {
        self.submit(BcIo {
            op: FLUSH,
            ..BcIo::default()
        })
    }

    pub(crate) fn activate(&mut self) -> Result<(), Error> {
        self.submit(BcIo {
            op: ACTIVATE,
            ..BcIo::default()
        })
    }

    pub(crate) fn set_class(&mut self, class: IoClass) {
        self.submit(BcIo {
            op: CLASS,
            class: class as u32,
            ..BcIo::default()
        })
        .unwrap();
    }

    pub(crate) fn begin(&mut self) {
        self.submit(BcIo {
            op: BEGIN,
            ..BcIo::default()
        })
        .unwrap();
    }

    pub(crate) fn commit(&mut self) -> Result<(), Error> {
        self.submit(BcIo {
            op: COMMIT,
            ..BcIo::default()
        })
    }

    pub(crate) fn prepare_wait(&mut self) -> Result<bool, Error> {
        let r = ffi::bc_prepare_wait(self.id);
        status(r.status)?;
        Ok(r.sectors != 0)
    }

    pub(crate) fn poll(&mut self) -> Result<Option<Completion>, Error> {
        let r = ffi::bc_poll(self.id);
        status(r.status)?;
        Ok(match r.op {
            0 => None,
            READ => {
                let Slot::Buffer(data) = self.host_mut().tokens.take(r.buf.token) else {
                    unreachable!()
                };
                Some(Completion::Read {
                    sector: r.sector,
                    data,
                })
            }
            WRITE => Some(Completion::Write {
                sector: r.sector,
                sectors: r.sectors,
            }),
            FLUSH => Some(Completion::Flush),
            _ => return Err(Error::Device),
        })
    }
}

impl<D> Drop for Owner<D> {
    fn drop(&mut self) {
        if !self.host.is_empty() {
            assert_eq!(ffi::bc_close(self.id, true), 0);
        }
    }
}
