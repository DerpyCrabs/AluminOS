//! Original R615/r000 initialization encoding, independent of the OS interface.
//! Wire references: NVIDIA MIT gsp_init_args.h and msgq_priv.h, tag 615.78.08.
//! These functions initialize CPU-owned buffers before DMA publication.
#![forbid(unsafe_code)]
use crate::derpl_bridge::nvidia_gpu_ctrl as ctrl;

pub const PAGE: usize = 4096;
pub const QUEUE_BYTES: usize = 0x40000;
pub const SHARED_BYTES: usize = PAGE + 2 * QUEUE_BYTES;
pub const COMMAND: usize = PAGE;
pub const STATUS: usize = PAGE + QUEUE_BYTES;
pub const SLOTS: u32 = 63;
pub const LOG_BYTES: usize = 65536;
pub const LOG_COUNT: usize = 8;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Bounds,
    Address,
    Header,
    Counter,
    Packet,
    Sequence,
    Timeout,
    Clock,
}
type Result<T> = core::result::Result<T, Error>;

fn check(code:u32)->Result<()> {
    Err(match code {
        0=>return Ok(()),
        ctrl::BOUNDS=>Error::Bounds,
        ctrl::ADDRESS=>Error::Address,
        ctrl::HEADER=>Error::Header,
        ctrl::COUNTER=>Error::Counter,
        ctrl::SEQUENCE=>Error::Sequence,
        ctrl::TIMEOUT=>Error::Timeout,
        ctrl::CLOCK=>Error::Clock,
        _=>Error::Packet,
    })
}

fn encode<const N:usize>(write:impl FnOnce(&mut [u8])->u32)->Result<[u8;N]> {
    let mut out=[0;N];
    check(write(&mut out))?;
    Ok(out)
}

fn read32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}
/// LibOS3 logs carry a put pointer followed by their own physical address.
/// Unlike the old LibOS2 format, this is not a list of every page address.
pub fn initialize_log(out: &mut [u8], base: u64) -> Result<()> {
    check(ctrl::nvctrl_log(base,out))
}

pub fn libos_arguments(rm: u64, logs: [u64; LOG_COUNT]) -> Result<[u8; PAGE]> {
    encode(|out|ctrl::nvctrl_libos(rm,&logs,out))
}

/// Raw PTEs include the page table itself. Only the command header is ours;
/// the firmware initializes the status header. Head/tail live in BAR0 in v2.
pub fn initialize_shared(out: &mut [u8], base: u64) -> Result<()> {
    check(ctrl::nvctrl_shared(base,out))
}

/// Strictly validate our supported geometry before trusting firmware offsets.
/// Minor revisions are compatible; unknown major revisions are not.
pub fn validate_status_header(bytes: &[u8]) -> Result<()> {
    check(ctrl::nvctrl_header(bytes))
}

/// v2 uses wrapping monotonic counters, not modulo-slot indices. All 63 slots
/// can be occupied; a distance larger than capacity is corrupt state.
pub fn occupied(producer: u32, consumer: u32) -> Result<u32> {
    let q=ctrl::nvctrl_queue(producer,producer,consumer,false,false);
    check(q.error)?;
    Ok(q.used)
}
/// A core resume clears MMIO queue indices, but does not revoke published
/// slots. Only this known zero reset may use the last validated producer.
pub fn resumed_producer(observed: u32, cached: u32, consumer: u32, resuming: bool) -> Result<u32> {
    let q=ctrl::nvctrl_queue(observed,cached,consumer,resuming,false);
    check(q.error)?;
    Ok(q.head)
}

pub fn rm_arguments(shared: u64, monitor: u64, ucodes_radix: u64, ucodes_size: usize) -> Result<[u8; 184]> {
    encode(|out|ctrl::nvctrl_rm_args(shared,monitor,ucodes_radix,ucodes_size as u64,out))
}

/// GSP_INIT for our pinned x86-64 QEMU/KVM passthrough contract. These are
/// firmware capabilities, not an exported OS API or a Linux identity.
pub fn init_request(pci_id: u32, subsystem: u32, revision: u32, bdf: u64) -> [u8; PAGE] {
    encode(|out|ctrl::nvctrl_init(pci_id,subsystem,revision,bdf,out)).expect("fixed GSP init page")
}

/// Normal driver unload, with no PM transition or forced teardown flags.
/// This command is fire-and-forget; completion is the suspended mailbox bit.
pub fn suspend_request(sequence: u64) -> Result<[u8; PAGE]> {
    encode(|out|ctrl::nvctrl_suspend(sequence,out))
}

/// A complete, unfragmented GMC response. The returned payload is bounded by
/// both transport lengths before callers may interpret firmware-owned bytes.
#[derive(Debug, PartialEq, Eq)]
pub struct Response<'a> {
    pub status: u32,
    pub payload: &'a [u8],
}
/// The supported R615 fire-and-forget EXEC_HS_BINARY callback. All addresses
/// are local VRAM; this descriptor never grants authority over host memory.
#[derive(Debug, PartialEq, Eq)]
pub struct HsBinary {
    pub imem: u64,
    pub dmem: u64,
    pub code_va: u32,
    pub code_pa: u32,
    pub code_bytes: u32,
    pub data_pa: u32,
    pub data_bytes: u32,
    pub signature: u32,
    pub ucode: u32,
}
pub fn hs_binary(packet: &[u8], vram_limit: u64) -> Result<HsBinary> {
    check(ctrl::nvctrl_hs(packet,vram_limit))?;
    let p=&packet[64..144];
    let h = HsBinary {
        imem: u64::from_le_bytes(p[..8].try_into().unwrap()),
        dmem: u64::from_le_bytes(p[8..16].try_into().unwrap()),
        code_va: read32(p, 32), code_pa: read32(p, 36), code_bytes: read32(p, 40),
        data_pa: read32(p, 48), data_bytes: read32(p, 52),
        signature: read32(p, 56), ucode: read32(p, 64),
    };
    Ok(h)
}

fn decoded(packet:&[u8],start:usize,reply:ctrl::Reply)->Result<Response<'_>> {
    check(reply.error)?;
    Ok(Response {status:reply.status,payload:&packet[start..start+reply.bytes]})
}
pub fn response(packet: &[u8], command: u32, sequence: u64) -> Result<Response<'_>> {
    decoded(packet,64,ctrl::nvctrl_reply(packet,true,command,sequence))
}

/// Read BAR1's firmware-owned root from the R615 GMC static-config NVKV stream.
/// This reports an address, not authority to replace the root or its mappings.
/// Wire layout: NVIDIA MIT nvkv.h and gmcapi_gsp_config.h, NVGMC_SC_BAR1_PDE_BASE.
pub fn bar1_root(payload:&[u8],framebuffer_bytes:u64)->Result<Option<u64>> {
    let root=ctrl::nvctrl_root(payload,framebuffer_bytes);
    check(root.error)?;
    Ok((root.address!=0).then_some(root.address))
}

/// Firmware owns the status header until it publishes compatible geometry.
/// Both elapsed time and read count are bounded, including a stalled clock.
pub fn wait_status_header(
    mut read: impl FnMut() -> Result<[u8; 32]>,
    mut now_ns: impl FnMut() -> u64,
    timeout_ns: u64,
    max_reads: usize,
) -> Result<()> {
    let start=now_ns();
    let mut previous=start;
    for left in (1..=max_reads).rev() {
        let header=read()?;
        if validate_status_header(&header).is_ok() {return Ok(());}
        let now=now_ns();
        let remaining=u32::try_from(left).unwrap_or(u32::MAX);
        let status=ctrl::nvctrl_status_poll(&header,start,previous,now,remaining,timeout_ns);
        if status!=ctrl::BUSY {return check(status);}
        previous=now;
        core::hint::spin_loop();
    }
    Err(Error::Timeout)
}

/// Legacy RM object RPC carried by the same queue, using NVDM type 0x25.
/// The wire protocol is private to the firmware adapter, not an OS ABI.
#[cfg_attr(not(test), expect(dead_code, reason="Raw RM frames are exercised by the wire tests"))]
pub fn rm_request(function: u32, sequence: u32, payload: &[u8]) -> Result<[u8; PAGE]> {
    encode(|out|ctrl::nvctrl_raw(function,sequence,payload,out))
}
pub fn rm_alloc(sequence: u32, client: u32, parent: u32, object: u32, class: u32,
    parameters: &[u8]) -> Result<[u8; PAGE]> {
    let obj=ctrl::Object {seq:sequence,client,parent,handle:object,class_id:class};
    encode(|out|ctrl::nvctrl_request(103,obj,parameters,out))
}
/// Import an owned contiguous coherent RAM extent for NISO display DMA.
/// R615 ALLOC_MEMORY v13_01 sends page numbers, not host virtual pointers.
pub fn rm_display_memory(sequence:u32,client:u32,device:u32,memory:u32,address_:u64,bytes:usize)->Result<[u8;PAGE]> {
    let obj=ctrl::Object {seq:sequence,client,parent:device,handle:memory,class_id:0};
    encode(|out|ctrl::nvctrl_memory(obj,true,address_,bytes as u64,0,out))
}
/// Register host-owned contiguous VRAM with GSP; this does not allocate from its private heap.
pub fn rm_scanout_memory(sequence:u32,client:u32,device:u32,memory:u32,base:u64,bytes:u64)->Result<[u8;PAGE]> {
    rm_vram_memory(sequence,client,device,memory,base,bytes,0)
}
/// ALLOC_MEMORY v13_01 format is the memory descriptor's PTE kind (R615 rpc.c).
pub fn rm_vram_memory(sequence:u32,client:u32,device:u32,memory:u32,base:u64,bytes:u64,kind:u8)->Result<[u8;PAGE]> {
    let obj=ctrl::Object {seq:sequence,client,parent:device,handle:memory,class_id:0};
    encode(|out|ctrl::nvctrl_memory(obj,false,base,bytes,kind.into(),out))
}
pub fn rm_free(sequence: u32, client: u32, parent: u32, object: u32) -> Result<[u8; PAGE]> {
    let obj=ctrl::Object {seq:sequence,client,parent,handle:object,class_id:0};
    encode(|out|ctrl::nvctrl_request(10,obj,&[],out))
}
pub fn rm_response(packet: &[u8], function: u32, sequence: u32) -> Result<Response<'_>> {
    decoded(packet,56,ctrl::nvctrl_reply(packet,false,function,sequence.into()))
}

/// Match object identity and parameter size before trusting returned metadata.
pub fn rm_object_response<'a>(packet: &'a [u8], request: &[u8; PAGE]) -> Result<Response<'a>> {
    decoded(packet,56,ctrl::nvctrl_object(packet,request))
}

pub fn rm_control(sequence:u32,client:u32,object:u32,command:u32,params:&[u8])->Result<[u8;PAGE]> {
    let obj=ctrl::Object {seq:sequence,client,parent:object,handle:command,class_id:0};
    encode(|out|ctrl::nvctrl_request(76,obj,params,out))
}

/// RM engine selection, independent of the method class bound to a subchannel.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ChannelEngine { Graphics, Copy2, VideoDecode(u8) }
impl ChannelEngine {
    pub const fn rm_type(self)->u32 {match self {Self::Graphics=>1,Self::Copy2=>11,Self::VideoDecode(index)=>0x13+index as u32}}
}

/// R615 public channel allocation parameters (376 bytes, eight subdevices).
/// One idle COPY2 channel, with owned VRAM instance/USERD and coherent RAM
/// GPFIFO and method-save backing. RAMFC aliases the instance's first 512 B.
#[cfg_attr(not(test), expect(dead_code, reason="Public COPY2 constructor for ordinary channels"))]
pub fn rm_channel(sequence:u32,client:u32,group:u32,channel:u32,context:u32,
    instance:u64,userd:u64,methods:u64,method_bytes:usize)->Result<[u8;PAGE]> {
    rm_engine_channel(sequence,client,group,channel,context,ChannelEngine::Copy2,
        instance,userd,methods,method_bytes)
}

/// Private retained kernel COPY2 owner also initializes registered GR scratch.
/// alloc_channel.h CHANNEL_DENY_PHYSICAL_MODE_CE bit7 forces unprivileged CE
/// even for a kernel owner. Clear it only here; ordinary GR/video allocations
/// continue to deny physical access. Internal kernel privilege remains 0x16.
pub fn rm_owned_copy_channel(sequence:u32,client:u32,group:u32,channel:u32,context:u32,
    instance:u64,userd:u64,methods:u64,method_bytes:usize)->Result<[u8;PAGE]> {
    let obj=ctrl::Object {seq:sequence,client,parent:group,handle:channel,class_id:0};
    let args=ctrl::ChannelAllocation {context,engine:ChannelEngine::Copy2.rm_type(),instance,userd,
        methods,bytes:method_bytes as u64,fifo:0x220000};
    encode(|out|ctrl::nvctrl_channel(obj,args,true,out))
}

/// Graphics and compute share the GR engine; their objects select the method
/// class. Backing must stay owned until RM has freed the channel.
pub fn rm_engine_channel(sequence:u32,client:u32,group:u32,channel:u32,context:u32,
    engine:ChannelEngine,instance:u64,userd:u64,methods:u64,method_bytes:usize)->Result<[u8;PAGE]> {
    rm_engine_channel_at(sequence,client,group,channel,context,engine,instance,userd,methods,method_bytes,0x220000)
}

/// Each channel owns a distinct ring inside its shared GPU address space.
pub fn rm_engine_channel_at(sequence:u32,client:u32,group:u32,channel:u32,context:u32,
    engine:ChannelEngine,instance:u64,userd:u64,methods:u64,method_bytes:usize,fifo:u64)->Result<[u8;PAGE]> {
    let obj=ctrl::Object {seq:sequence,client,parent:group,handle:channel,class_id:0};
    let args=ctrl::ChannelAllocation {context,engine:engine.rm_type(),instance,userd,
        methods,bytes:method_bytes as u64,fifo};
    encode(|out|ctrl::nvctrl_channel(obj,args,false,out))
}

/// NV_NVDEC_ALLOCATION_PARAMETERS from the pinned NVIDIA MIT RM ABI.
pub fn video_allocation(instance:u8)->Result<[u8;12]> {
    encode(|out|ctrl::nvctrl_parameters(instance.into(),0,out))
}

/// Request contiguous, GPU-cacheable local memory with forced alignment.
#[cfg(test)]
pub fn vram_request(bytes:u64,alignment:u64)->Result<[u8;128]> {
    encode(|out|ctrl::nvctrl_parameters(bytes,alignment,out))
}
// Several replies share the query entry point. Pin the layout before dispatch.
fn query<const N:usize>(bytes:&[u8],key:u64,requested:u64)->Result<ctrl::Answer> {
    if bytes.len()!=N {return Err(Error::Bounds);}
    let answer=ctrl::nvctrl_query(bytes,key,requested);
    check(answer.error)?;
    Ok(answer)
}
/// Validate a local extent; callers must retain its corresponding RM handle.
pub fn vram_extent(parameters: &[u8], limit: u64, requested: u64) -> Result<(u64,u64)> {
    let answer=query::<128>(parameters,limit,requested)?;
    Ok((answer.value,answer.size))
}

/// Fixed-size GPU_GET_CLASSLIST_V2 response; bound the count before indexing.
pub fn class_supported(parameters:&[u8],class:u32)->Result<bool> {
    Ok(query::<804>(parameters,class.into(),0)?.value!=0)
}

/// R615 INTERNAL_INTR_GET_KERNEL_TABLE: 128 padded 16-byte entries followed
/// by seven aligned subtree masks. Match the engine uniquely before routing.
pub fn notification_vector(parameters:&[u8],engine:u16)->Result<u32> {
    Ok(query::<2112>(parameters,engine.into(),0)?.value as u32)
}
/// Display uses its stall vector. Firmware may place it in a shared subtree,
/// so validate membership in the returned map rather than assume a category.
pub fn display_interrupt_vector(parameters:&[u8])->Result<u32> {
    Ok(query::<2112>(parameters,u64::MAX,0)?.value as u32)
}
/// The stable GMC MMU_FAULT_QUEUED event has no payload and needs no reply.
/// It is admitted only by the caller's explicit fault-recovery transaction.
pub fn mmu_fault_queued(packet:&[u8])->Result<bool> {
    match ctrl::nvctrl_mmu_event(packet) {
        0x40001=>Ok(true),
        status=>check(status).map(|()|false),
    }
}

/// Copy only the bounded single-slot packet, rounded to the queue's u16 access
/// width. The producer/consumer indices still advance by one complete slot.
#[derive(Debug,PartialEq,Eq)]
pub enum TransferError<E> { Wire(Error), Access(E) }
fn packet_words(header:&[u8])->Result<usize> {
    let bytes=ctrl::nvctrl_slot(read32(header,4));
    if bytes==0 {return Err(Error::Bounds);}
    Ok(bytes/2)
}
pub fn write_packet<E>(packet:&[u8;PAGE],mut write:impl FnMut(usize,u16)->core::result::Result<(),E>)
    ->core::result::Result<(),TransferError<E>> {
    let words=packet_words(packet).map_err(TransferError::Wire)?;
    for (i,word) in packet[..words*2].chunks_exact(2).enumerate() {
        write(i*2,u16::from_le_bytes(word.try_into().unwrap())).map_err(TransferError::Access)?;
    }
    Ok(())
}
pub fn read_packet<E>(mut read:impl FnMut(usize)->core::result::Result<u16,E>)
    ->core::result::Result<[u8;PAGE],TransferError<E>> {
    let mut packet=[0;PAGE];
    for i in 0..4 {packet[i*2..i*2+2].copy_from_slice(&read(i*2).map_err(TransferError::Access)?.to_le_bytes());}
    let words=packet_words(&packet).map_err(TransferError::Wire)?;
    for i in 4..words {packet[i*2..i*2+2].copy_from_slice(&read(i*2).map_err(TransferError::Access)?.to_le_bytes());}
    Ok(packet)
}

/// Bounded multi-record control RPC. Each record is independently framed;
/// continuation function 71 carries only the following payload bytes. This is
/// firmware transport, not a public AluminOS interface.
pub const CONTROL_MAX_PARAMETERS:usize=16384;
pub fn control_records(parameter_bytes:usize)->Result<usize> {
    let n=ctrl::nvctrl_count(parameter_bytes);
    if n==0 {return Err(Error::Bounds);}
    debug_assert!(parameter_bytes<=CONTROL_MAX_PARAMETERS);
    Ok(n as usize)
}
pub fn control_record(sequence:u32,client:u32,object:u32,command:u32,
    parameters:&[u8],index:usize)->Result<[u8;PAGE]> {
    let obj=ctrl::Object {seq:sequence,client,parent:object,handle:command,class_id:0};
    let index=u32::try_from(index).map_err(|_|Error::Sequence)?;
    encode(|out|ctrl::nvctrl_record(obj,parameters,index,out))
}

/// Assemble only the exact response to one outstanding control. An invalid
/// record poisons the exchange; partial output is never a successful result.
pub struct ControlReply(ctrl::Control);
#[derive(Debug,PartialEq,Eq)]
pub enum ControlProgress {More,Complete,Rejected(u32)}
impl ControlReply {
    pub fn new(sequence:u32,client:u32,object:u32,command:u32,parameters:usize)->Result<Self> {
        let count=control_records(parameters)?;
        if sequence==0 || sequence.checked_add(count as u32).is_none() {return Err(Error::Sequence);}
        Ok(Self(ctrl::Control {seq:sequence,client,object,command,parameters,..Default::default()}))
    }
    pub fn accept(&mut self,packet:&[u8],output:&mut [u8])->Result<ControlProgress> {
        let reply=ctrl::nvctrl_accept(&mut self.0,packet,output);
        if reply.error==ctrl::BUSY {return Ok(ControlProgress::More);}
        check(reply.error)?;
        Ok(if reply.status==0 {ControlProgress::Complete} else {ControlProgress::Rejected(reply.status)})
    }
}

/// Hardware identity shared with the Mesa bridge, not an RM or DRM ABI.
#[repr(C)]
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct RenderIdentity {
    pub chipset:u32,pub device_id:u32,pub revision:u32,
    pub domain:u32,pub bus:u32,pub device:u32,pub function:u32,
    /// Copy, 2D, 3D, inline/memory-to-memory, compute and GPFIFO classes.
    pub classes:[u32;6],
}
/// PCI fields come from the admitted function; chipset comes from its retained
/// PMC_BOOT_0 sample. Admit only hardware classes declared by the pinned
/// NVIDIA command headers: RM management classes can share their low byte.
pub fn render_identity(boot0:u32,pci_id:u32,revision:u32,address:[u32;4],classes:&[u8])->Result<RenderIdentity> {
    let mut selected=[0;6];
    let id=ctrl::nvctrl_identity(boot0,pci_id,revision,&address,classes,&mut selected);
    check(id.error)?;
    Ok(RenderIdentity {chipset:id.chipset,device_id:id.device_id,revision:id.revision,domain:id.domain,
        bus:id.bus,device:id.device,function:id.function,classes:selected})
}
/// Native shader topology from GR_GET_INFO_V2 and enabled GPC/TPC masks.
#[repr(C)]
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct RenderInfo {
    pub name:[u8;64],pub sm:u32,pub tpc_count:u32,pub mp_per_tpc:u32,
    pub max_warps_per_mp:u32,pub gpc_count:u32,pub identity:RenderIdentity,
    pub memory:RenderMemory,pub native_heap:u64,pub compression:RenderCompression,
}
/// FB_GET_INFO_V2 values converted from KiB. Free space is a query snapshot,
/// never a promise that a later allocation will succeed.
#[repr(C)]
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct RenderMemory {pub physical:u64,pub heap:u64,pub free:u64,pub mappable:u64}
pub fn render_memory_request()->[u8;1028] {
    encode(|out|ctrl::nvctrl_parameters(0,0,out)).expect("fixed FB_GET_INFO_V2 request")
}
pub fn render_memory(reply:&[u8])->Result<RenderMemory> {
    let m=ctrl::nvctrl_heap(reply);
    check(m.error)?;
    Ok(RenderMemory {physical:m.physical,heap:m.heap,free:m.free,mappable:m.mappable})
}
pub fn render_info_request()->[u8;528] {
    encode(|out|ctrl::nvctrl_parameters(0,0,out)).expect("fixed GR_GET_INFO_V2 request")
}
pub fn render_gpc_mask(reply:&[u8])->Result<u32> {
    Ok(query::<24>(reply,u64::MAX,0)?.value as u32)
}
pub fn render_tpc_mask(gpc:u32,reply:&[u8])->Result<u32> {
    Ok(query::<24>(reply,gpc.into(),0)?.value as u32)
}
pub fn render_info(name:&[u8],info:&[u8],gpc_mask:u32,tpc_masks:&[u32;32])->Result<RenderInfo> {
    let mut label=[0;64];
    let t=ctrl::nvctrl_topology(name,info,gpc_mask,tpc_masks,&mut label);
    check(t.error)?;
    Ok(RenderInfo {name:label,sm:t.sm,tpc_count:t.tpc_count,mp_per_tpc:t.mp_per_tpc,
        max_warps_per_mp:t.max_warps_per_mp,gpc_count:t.gpc_count,identity:RenderIdentity::default(),
        memory:RenderMemory::default(),native_heap:0,compression:RenderCompression::default()})
}

/// R615 GPU_GET_ENGINE_PARTNERLIST for the GR0 runqueue of our channel class.
/// The returned copy engine ordinal is allocation authority only after the
/// firmware exchange authenticates this response; no fixed CE instance is used.
pub fn gr_copy_partner_request(channel_class:u32)->[u8;144] {
    encode(|out|ctrl::nvctrl_parameters(channel_class.into(),0,out)).expect("fixed engine list request")
}
pub fn gr_copy_partner(channel_class:u32,reply:&[u8])->Result<Option<u32>> {
    let value=query::<144>(reply,channel_class.into(),0)?.value;
    Ok((value!=0).then_some(value as u32))
}

/// Actual GSP memory-system policy, not permission to allocate compressed images.
/// mode is the firmware policy mask:bit0 one-to-one,bit1 one-to-four,bit2 raw.
/// flags:bit0 backing disabled,bit1 post-L2 disabled,bit2 ECC,bit3 prefill,bit4 FBPA.
#[repr(C)]
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct RenderCompression {
    pub mode:u32,pub flags:u32,pub page_size:u32,pub page_shift:u32,
    pub ltc_count:u32,pub lts_per_ltc:u32,pub ram_type:u32,pub reserved:u32,
    pub l2_cache_bytes:u64,
}
pub const MEMSYS_STATIC_CONFIG_COMMAND:u32=0x20800a1c;
pub const MEMSYS_STATIC_CONFIG_BYTES:usize=40;
pub fn render_compression(reply:&[u8])->Result<RenderCompression> {
    let m=ctrl::nvctrl_compression(reply);
    check(m.error)?;
    Ok(RenderCompression {mode:m.mode,flags:m.flags,page_size:m.page_size,page_shift:m.page_shift,
        ltc_count:m.ltc_count,lts_per_ltc:m.lts_per_ltc,ram_type:m.ram_type,reserved:0,l2_cache_bytes:m.l2_cache_bytes})
}

/// NIL block-linear mode packs y_log2 at 4 and z_log2 at 8; each is 0..5.
/// Layout is consumed by image commands, while allocation owns kind/tag policy.
pub fn compressed_layout(kind:u8,tile_mode:u16)->bool {
    ctrl::nvctrl_layout(kind.into(),tile_mode.into())
}

#[test]
fn raw_rm_preserves_caller_payload_and_rejects_wide_indices() {
    for function in [10,76,103] {
        let data=[1,2,3,4,5];
        let packet=rm_request(function,7,&data).unwrap();
        assert_eq!(rm_response(&packet,function,7).unwrap().payload,data);
    }
    assert_eq!(control_record(1,2,3,4,&[],usize::MAX),Err(Error::Sequence));
    assert_eq!(control_records(usize::MAX),Err(Error::Bounds));
    assert_eq!(render_gpc_mask(&[0;128]),Err(Error::Bounds));
}
