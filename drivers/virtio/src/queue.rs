//! Reusable split ring, fixed-size buffers with direct or request/response chains. No indirect,
//! event-index, packed-ring or in-order features are negotiated by this version.
use crate::vq_ffi::{self as vq, VqDescriptor, VqLayout, VqPlan, VqRequest, VqResult};
use crate::{Error, QueueMemory, Width};
use core::mem::ManuallyDrop;

const INIT: u32 = 1;
const DIRECT: u32 = 2;
const CHAIN: u32 = 3;
const POP: u32 = 4;
const ARM: u32 = 5;
const SUPPRESS: u32 = 6;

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
        Self::from_wire(vq::vq_layout(
            size.into(),
            large_count.into(),
            large_stride as u64,
            small_stride as u64,
        ))
    }
    pub(crate) fn profile(profile: u32, index: u16, size: u16) -> Result<Self, Error> {
        Self::from_wire(vq::vq_profile(profile, index.into(), size.into()))
    }
    fn from_wire(l: VqLayout) -> Result<Self, Error> {
        vq::check(l.status)?;
        Ok(Self {
            size: l.size as u16,
            available: l.available as usize,
            used: l.used as usize,
            buffers: l.buffers as usize,
            stride: l.stride as usize,
            large_count: l.large as u16,
            small_stride: l.small as usize,
            bytes: usize::try_from(l.bytes).map_err(|_| Error::Bounds)?,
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
struct QueueHandle(u64);

impl Drop for QueueHandle {
    fn drop(&mut self) {
        // Bound handles belong to the device until its reset completes.
        vq::vq_close(self.0);
    }
}

pub struct SplitQueue<M: QueueMemory, const N: usize> {
    memory: ManuallyDrop<M>,
    layout: Layout,
    handle: QueueHandle,
}

impl<M: QueueMemory, const N: usize> SplitQueue<M, N> {
    pub fn new(memory: M, layout: Layout) -> Result<Self, Error> {
        let memory = ManuallyDrop::new(memory);
        let wire = vq::vq_layout(
            layout.size.into(),
            layout.large_count.into(),
            layout.stride as u64,
            layout.small_stride as u64,
        );
        if Layout::from_wire(wire)? != layout || usize::from(layout.size) > N {
            return Err(Error::Bounds);
        }
        let id = vq::vq_open(wire, memory.address(), memory.len() as u64);
        if id == 0 {
            return Err(Error::Bounds);
        }
        let mut q = Self {
            memory,
            layout,
            handle: QueueHandle(id),
        };
        q.run(VqRequest {
            op: INIT,
            ..Default::default()
        })?;
        Ok(q)
    }
    pub(crate) fn handle(&self) -> u64 {
        self.handle.0
    }
    pub(crate) fn outstanding(&self) -> u32 {
        vq::vq_state(self.handle()).outstanding
    }
    pub fn layout(&self) -> Layout {
        self.layout
    }
    pub fn addresses(&self) -> (u64, u64, u64) {
        let state = vq::vq_state(self.handle());
        (state.base, state.avail_addr, state.used_addr)
    }
    pub fn free_id(&self) -> Option<u16> {
        u16::try_from(vq::vq_state(self.handle()).free).ok()
    }
    fn offset(&self, id: u16, offset: usize, len: usize, width: u32) -> Result<usize, Error> {
        let at = vq::vq_buffer(self.handle(), id.into(), offset as u64, len as u64, width);
        if at == u64::MAX {
            Err(Error::Bounds)
        } else {
            Ok(at as usize)
        }
    }
    pub fn read_buffer(&mut self, id: u16, offset: usize, width: Width) -> Result<u64, Error> {
        let o = self.offset(id, offset, width.bytes(), width.bytes() as u32)?;
        self.memory.read(o, width)
    }
    pub fn write_buffer(
        &mut self,
        id: u16,
        offset: usize,
        width: Width,
        value: u64,
    ) -> Result<(), Error> {
        let o = self.offset(id, offset, width.bytes(), width.bytes() as u32)?;
        self.memory.write(o, width, value)
    }
    pub fn read_payload(&mut self, id: u16, offset: usize, output: &mut [u8]) -> Result<(), Error> {
        let at = self.offset(id, offset, output.len(), 0)?;
        self.memory.read_payload(at, output)
    }
    pub fn write_payload(&mut self, id: u16, offset: usize, input: &[u8]) -> Result<(), Error> {
        let at = self.offset(id, offset, input.len(), 0)?;
        self.memory.write_payload(at, input)
    }
    pub fn fill_payload(
        &mut self,
        id: u16,
        offset: usize,
        length: usize,
        value: u32,
    ) -> Result<(), Error> {
        let at = self.offset(id, offset, length, 0)?;
        self.memory.fill_payload(at, length, value)
    }
    fn descriptor(&mut self, d: VqDescriptor) -> Result<(), Error> {
        let at = d.at as usize;
        self.memory.write(at, Width::U32, d.low.into())?;
        self.memory.write(at + 4, Width::U32, d.high.into())?;
        self.memory.write(at + 8, Width::U32, d.len.into())?;
        self.memory.write(at + 12, Width::U16, d.flags.into())?;
        self.memory.write(at + 14, Width::U16, d.next.into())
    }
    fn apply(&mut self, p: VqPlan) -> Result<u32, Error> {
        if matches!(p.op, DIRECT | CHAIN) {
            self.descriptor(p.head)?;
            if p.op == CHAIN {
                self.descriptor(p.tail)?;
            }
        }
        if p.op != POP {
            self.memory
                .write(p.slot as usize, Width::U16, p.value.into())?;
        }
        if matches!(p.op, DIRECT | CHAIN) {
            self.memory.publish();
            self.memory
                .write(p.addr as usize, Width::U16, p.next.into())?;
        }
        if matches!(p.op, ARM | SUPPRESS) {
            self.memory.notification_barrier();
        }
        if matches!(p.op, POP | ARM) {
            let idx = self.memory.read(p.addr as usize, Width::U16)?;
            self.memory.acquire();
            return Ok(idx as u32);
        }
        Ok(0)
    }
    fn run(&mut self, request: VqRequest) -> Result<(u64, VqResult), Error> {
        let id = self.handle();
        let p = vq::vq_begin(id, request);
        vq::check(p.status)?;
        let idx = self.apply(p);
        let result = vq::vq_applied(id, p.seq, idx.is_ok(), idx.unwrap_or_default());
        idx?;
        vq::check(result.status)?;
        Ok((p.seq, result))
    }
    pub(crate) fn post(&mut self, request: VqRequest) -> Result<(), Error> {
        self.run(request).map(|_| ())
    }
    pub fn submit(&mut self, id: u16, len: u32, writable: bool) -> Result<(), Error> {
        self.post(VqRequest {
            op: DIRECT,
            head: id.into(),
            len,
            writable,
            ..Default::default()
        })
    }
    /// Publish a readable request followed by a writable response. Only the
    /// head may complete; both buffers stay inaccessible until that completion.
    pub fn submit_request(
        &mut self,
        head: u16,
        request_len: u32,
        tail: u16,
        response_len: u32,
    ) -> Result<(), Error> {
        self.post(VqRequest {
            op: CHAIN,
            head: head.into(),
            len: request_len,
            tail: tail.into(),
            response: response_len,
            ..Default::default()
        })
    }
    pub fn before_doorbell(&mut self) {
        self.memory.before_doorbell();
    }
    /// Advisory suppression only: in-flight/spurious interrupts can still arrive.
    /// Does not mask a PCI vector, reset the device or reclaim any descriptor.
    pub fn suppress_notifications(&mut self) -> Result<(), Error> {
        self.post(VqRequest {
            op: SUPPRESS,
            ..Default::default()
        })
    }
    /// Enable used-buffer notifications, then recheck after a full DMA barrier.
    /// Returns true if work is already pending: the caller must not sleep on an
    /// empty-queue assumption. No completion is consumed, preserving backpressure.
    /// False alone does NOT authorize sleeping: the owner must also close its
    /// IRQ epoch/park race. Transport IRQ routing must be admitted separately.
    pub fn arm_notifications(&mut self) -> Result<bool, Error> {
        let (_, result) = self.run(VqRequest {
            op: ARM,
            ..Default::default()
        })?;
        Ok(result.pending)
    }
    pub fn pop_used(&mut self) -> Result<Option<Completion>, Error> {
        Ok(self.pop()?.map(|(completion, _)| completion))
    }
    pub(crate) fn pop(&mut self) -> Result<Option<(Completion, u64)>, Error> {
        let (seq, result) = self.run(VqRequest {
            op: POP,
            ..Default::default()
        })?;
        if !result.pending {
            return Ok(None);
        }
        let at = result.at as usize;
        let fields = self.memory.read(at, Width::U32).and_then(|head| {
            self.memory
                .read(at + 4, Width::U32)
                .map(|len| (head as u32, len as u32))
        });
        let (head, len) = fields.unwrap_or_default();
        let done = vq::vq_complete(self.handle(), seq, fields.is_ok(), head, len);
        fields?;
        vq::check(done.status)?;
        Ok(Some((
            Completion {
                id: head as u16,
                len,
            },
            done.ticket,
        )))
    }
    /// # Safety
    /// The exact requester's whole-device reset must have completed, with status
    /// read back as zero, and it must remain quiescent until storage is reclaimed.
    /// Used descriptors alone do not prove ring memory quiescence.
    pub unsafe fn into_memory_quiesced(self) -> M {
        ManuallyDrop::into_inner(self.memory)
    }
}
