//! Reusable split ring, fixed-size buffers with direct or request/response chains. No indirect,
//! event-index, packed-ring or in-order features are negotiated by this version.
use crate::{Error, QueueMemory, Width};
use core::mem::ManuallyDrop;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub size: u16,
    pub available: usize,
    pub used: usize,
    pub buffers: usize,
    pub stride: usize,
    pub large_count: u16,
    pub small_stride: usize,
    pub bytes: usize,
}
impl Layout {
    pub fn new(size: u16, stride: usize) -> Result<Self, Error> {
        Self::with_size_classes(size, size, stride, stride)
    }
    pub fn with_size_classes(
        size: u16,
        large_count: u16,
        large_stride: usize,
        small_stride: usize,
    ) -> Result<Self, Error> {
        if size == 0 || !size.is_power_of_two() || size > 32768 || large_count > size {
            return Err(Error::Queue);
        }
        if large_stride == 0
            || large_stride > u32::MAX as usize
            || large_stride % 4 != 0
            || small_stride == 0
            || small_stride > u32::MAX as usize
            || small_stride % 4 != 0
        {
            return Err(Error::Bounds);
        }
        let n = usize::from(size);
        let large = usize::from(large_count);
        let small = n - large;
        let available = 16 * n;
        let used = (available + 6 + 2 * n + 3) & !3;
        let buffers = (used + 6 + 8 * n + 15) & !15;
        let large_bytes = large.checked_mul(large_stride).ok_or(Error::Bounds)?;
        let small_bytes = small.checked_mul(small_stride).ok_or(Error::Bounds)?;
        let bytes = buffers
            .checked_add(large_bytes)
            .and_then(|b| b.checked_add(small_bytes))
            .ok_or(Error::Bounds)?;
        Ok(Self {
            size,
            available,
            used,
            buffers,
            stride: large_stride,
            large_count,
            small_stride,
            bytes,
        })
    }
    pub fn slot_stride(&self, id: u16) -> usize {
        if id < self.large_count {
            self.stride
        } else {
            self.small_stride
        }
    }
    pub fn slot_offset(&self, id: u16) -> usize {
        let idx = usize::from(id);
        let large = usize::from(self.large_count);
        if idx <= large {
            self.buffers + idx * self.stride
        } else {
            self.buffers + large * self.stride + (idx - large) * self.small_stride
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Completion {
    pub id: u16,
    pub len: u32,
}
pub struct SplitQueue<M: QueueMemory, const N: usize> {
    memory: ManuallyDrop<M>,
    layout: Layout,
    live: [bool; N],
    lengths: [u32; N],
    writable: [bool; N],
    tails: [Option<u16>; N],
    is_tail: [bool; N],
    available: u16,
    used: u16,
    outstanding: u16,
    poisoned: bool,
}
impl<M: QueueMemory, const N: usize> SplitQueue<M, N> {
    pub fn new(memory: M, layout: Layout) -> Result<Self, Error> {
        // Quarantine even malformed allocations: a backend may already have published them.
        let memory = ManuallyDrop::new(memory);
        if Layout::with_size_classes(
            layout.size,
            layout.large_count,
            layout.stride,
            layout.small_stride,
        )? != layout
            || usize::from(layout.size) > N
            || memory.len() < layout.bytes
            || memory.address() % 16 != 0
            || memory.address().checked_add(layout.bytes as u64).is_none()
        {
            return Err(Error::Bounds);
        }
        let mut q = Self {
            memory,
            layout,
            live: [false; N],
            lengths: [0; N],
            writable: [false; N],
            tails: [None; N],
            is_tail: [false; N],
            available: 0,
            used: 0,
            outstanding: 0,
            poisoned: false,
        };
        // Allocation contract is zero initialized. Suppress interrupts: polling only.
        q.memory.write(layout.available, Width::U16, 1)?;
        Ok(q)
    }
    pub fn layout(&self) -> Layout {
        self.layout
    }
    pub fn addresses(&self) -> (u64, u64, u64) {
        let base = self.memory.address();
        (
            base,
            base + self.layout.available as u64,
            base + self.layout.used as u64,
        )
    }
    pub fn free_id(&self) -> Option<u16> {
        (0..self.layout.size).find(|i| !self.live[usize::from(*i)])
    }
    fn buffer_offset(&self, id: u16, offset: usize, width: Width) -> Result<usize, Error> {
        if self.poisoned
            || id >= self.layout.size
            || self.live[usize::from(id)]
            || offset % width.bytes() != 0
            || offset
                .checked_add(width.bytes())
                .is_none_or(|e| e > self.layout.slot_stride(id))
        {
            return Err(Error::Bounds);
        }
        Ok(self.layout.slot_offset(id) + offset)
    }
    pub fn read_buffer(&mut self, id: u16, offset: usize, width: Width) -> Result<u64, Error> {
        let o = self.buffer_offset(id, offset, width)?;
        self.memory.read(o, width)
    }
    pub fn write_buffer(
        &mut self,
        id: u16,
        offset: usize,
        width: Width,
        value: u64,
    ) -> Result<(), Error> {
        let o = self.buffer_offset(id, offset, width)?;
        self.memory.write(o, width, value)
    }
    fn payload_offset(&self,id:u16,offset:usize,length:usize)->Result<usize,Error>{
        if self.poisoned||id>=self.layout.size||self.live[usize::from(id)]{return Err(Error::Bounds)}
        crate::payload_bounds(offset,length,self.layout.slot_stride(id))?;
        Ok(self.layout.slot_offset(id)+offset)
    }
    pub fn read_payload(&mut self,id:u16,offset:usize,output:&mut [u8])->Result<(),Error>{
        let at=self.payload_offset(id,offset,output.len())?;self.memory.read_payload(at,output)
    }
    pub fn write_payload(&mut self,id:u16,offset:usize,input:&[u8])->Result<(),Error>{
        let at=self.payload_offset(id,offset,input.len())?;self.memory.write_payload(at,input)
    }
    pub fn fill_payload(&mut self,id:u16,offset:usize,length:usize,value:u32)->Result<(),Error>{
        let at=self.payload_offset(id,offset,length)?;self.memory.fill_payload(at,length,value)
    }
    pub fn submit(&mut self, id: u16, len: u32, writable: bool) -> Result<(), Error> {
        if self.poisoned
            || id >= self.layout.size
            || self.live[usize::from(id)]
            || len == 0
            || len as usize > self.layout.slot_stride(id)
        {
            return Err(Error::Queue);
        }
        // Once any publication begins, errors make this queue permanently unusable.
        self.poisoned = true;
        let o = usize::from(id) * 16;
        let addr = self.memory.address() + self.layout.slot_offset(id) as u64;
        self.memory.write(o, Width::U32, addr as u32 as u64)?;
        self.memory.write(o + 4, Width::U32, addr >> 32)?;
        self.memory.write(o + 8, Width::U32, u64::from(len))?;
        self.memory
            .write(o + 12, Width::U16, if writable { 2 } else { 0 })?;
        self.memory.write(o + 14, Width::U16, 0)?;
        let slot = self.layout.available + 4 + usize::from(self.available % self.layout.size) * 2;
        self.memory.write(slot, Width::U16, u64::from(id))?;
        self.memory.publish();
        let next = self.available.wrapping_add(1);
        self.memory
            .write(self.layout.available + 2, Width::U16, u64::from(next))?;
        self.live[usize::from(id)] = true;
        self.lengths[usize::from(id)] = len;
        self.writable[usize::from(id)] = writable;
        self.available = next;
        self.outstanding += 1;
        self.poisoned = false;
        Ok(())
    }
    /// Publish a readable request followed by a writable response. Only the
    /// head may complete; both buffers stay inaccessible until that completion.
    pub fn submit_request(
        &mut self, head: u16, request_len: u32, tail: u16, response_len: u32,
    ) -> Result<(), Error> {
        if self.poisoned || head == tail || head >= self.layout.size
            || tail >= self.layout.size || self.live[usize::from(head)]
            || self.live[usize::from(tail)] || request_len == 0 || response_len == 0
            || request_len as usize > self.layout.slot_stride(head)
            || response_len as usize > self.layout.slot_stride(tail)
        { return Err(Error::Queue); }
        self.poisoned = true;
        for (id, len, flags, next) in [(head, request_len, 1, tail), (tail, response_len, 2, 0)] {
            let offset = usize::from(id) * 16;
            let address = self.memory.address() + self.layout.slot_offset(id) as u64;
            self.memory.write(offset, Width::U32, address as u32 as u64)?;
            self.memory.write(offset + 4, Width::U32, address >> 32)?;
            self.memory.write(offset + 8, Width::U32, u64::from(len))?;
            self.memory.write(offset + 12, Width::U16, flags)?;
            self.memory.write(offset + 14, Width::U16, u64::from(next))?;
        }
        let slot = self.layout.available + 4 + usize::from(self.available % self.layout.size) * 2;
        self.memory.write(slot, Width::U16, u64::from(head))?;
        self.memory.publish();
        let next = self.available.wrapping_add(1);
        self.memory.write(self.layout.available + 2, Width::U16, u64::from(next))?;
        self.live[usize::from(head)] = true;
        self.live[usize::from(tail)] = true;
        self.tails[usize::from(head)] = Some(tail);
        self.is_tail[usize::from(tail)] = true;
        // The used length covers writable descriptors only (virtio 1.2 §2.7.8).
        self.lengths[usize::from(head)] = response_len;
        self.writable[usize::from(head)] = true;
        self.available = next;
        self.outstanding += 1;
        self.poisoned = false;
        Ok(())
    }
    pub fn before_doorbell(&mut self) {
        self.memory.before_doorbell();
    }
    /// Advisory suppression only: in-flight/spurious interrupts can still arrive.
    /// Does not mask a PCI vector, reset the device or reclaim any descriptor.
    pub fn suppress_notifications(&mut self) -> Result<(), Error> {
        if self.poisoned { return Err(Error::Queue); }
        self.poisoned = true;
        self.memory.write(self.layout.available, Width::U16, 1)?;
        self.memory.notification_barrier();
        self.poisoned = false;
        Ok(())
    }
    /// Enable used-buffer notifications, then recheck after a full DMA barrier.
    /// Returns true if work is already pending: the caller must not sleep on an
    /// empty-queue assumption. No completion is consumed, preserving backpressure.
    /// False alone does NOT authorize sleeping: the owner must also close its
    /// IRQ epoch/park race. Transport IRQ routing must be admitted separately.
    pub fn arm_notifications(&mut self) -> Result<bool, Error> {
        if self.poisoned { return Err(Error::Queue); }
        self.poisoned = true;
        self.memory.write(self.layout.available, Width::U16, 0)?;
        self.memory.notification_barrier();
        let index = self.memory.read(self.layout.used + 2, Width::U16)? as u16;
        self.memory.acquire();
        let pending = index.wrapping_sub(self.used);
        if pending > self.outstanding { return Err(Error::Queue); }
        self.poisoned = false;
        Ok(pending != 0)
    }
    pub fn pop_used(&mut self) -> Result<Option<Completion>, Error> {
        if self.poisoned {
            return Err(Error::Queue);
        }
        self.poisoned = true;
        let index = self.memory.read(self.layout.used + 2, Width::U16)? as u16;
        self.memory.acquire();
        let pending = index.wrapping_sub(self.used);
        if pending > self.outstanding {
            return Err(Error::Queue);
        }
        if pending == 0 {
            self.poisoned = false;
            return Ok(None);
        }
        let o = self.layout.used + 4 + usize::from(self.used % self.layout.size) * 8;
        let id = self.memory.read(o, Width::U32)? as u32;
        let len = self.memory.read(o + 4, Width::U32)? as u32;
        if id >= u32::from(self.layout.size)
            || !self.live[id as usize]
            || self.is_tail[id as usize]
            || len
                > if self.writable[id as usize] {
                    self.lengths[id as usize]
                } else {
                    0
                }
        {
            return Err(Error::Queue);
        }
        if let Some(tail) = self.tails[id as usize].take() {
            self.live[usize::from(tail)] = false;
            self.is_tail[usize::from(tail)] = false;
        }
        self.live[id as usize] = false;
        self.used = self.used.wrapping_add(1);
        self.outstanding -= 1;
        self.poisoned = false;
        Ok(Some(Completion { id: id as u16, len }))
    }
    /// # Safety
    /// The exact requester's whole-device reset must have completed, with status
    /// read back as zero, and it must remain quiescent until storage is reclaimed.
    /// Used descriptors alone do not prove ring memory quiescence.
    pub unsafe fn into_memory_quiesced(self) -> M {
        ManuallyDrop::into_inner(self.memory)
    }
}
