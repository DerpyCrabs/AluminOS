//! Original R615/r000 initialization encoding, independent of the OS interface.
//! Wire references: NVIDIA MIT gsp_init_args.h and msgq_priv.h, tag 615.78.08.
//! These functions initialize CPU-owned buffers before DMA publication.
#![forbid(unsafe_code)]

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

fn put32(out: &mut [u8], offset: usize, value: u32) {
    out[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}
fn put64(out: &mut [u8], offset: usize, value: u64) {
    out[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}
fn read32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}
fn address(base: u64, size: usize) -> Result<()> {
    if size == 0 || base == 0 || base & 4095 != 0
        || base.checked_add(size as u64).is_none_or(|end| end > 1 << 40)
    {
        return Err(Error::Address);
    }
    Ok(())
}

/// LibOS3 logs carry a put pointer followed by their own physical address.
/// Unlike the old LibOS2 format, this is not a list of every page address.
pub fn initialize_log(out: &mut [u8], base: u64) -> Result<()> {
    if out.len() != LOG_BYTES { return Err(Error::Bounds); }
    address(base, out.len())?;
    out.fill(0);
    put64(out, 8, base);
    Ok(())
}

pub fn libos_arguments(rm: u64, logs: [u64; LOG_COUNT]) -> Result<[u8; PAGE]> {
    address(rm, PAGE)?;
    for base in logs { address(base, LOG_BYTES)?; }
    let mut out = [0; PAGE];
    let names: [&[u8]; LOG_COUNT + 1] = [b"LOGINIT", b"LOGINTR", b"LOGRM", b"LOGMNOC",
        b"LOGDBG", b"LOGROOT", b"LOGRMON", b"LOGKRNL", b"RMARGS"];
    for (i, name) in names.into_iter().enumerate() {
        let id = name.iter().fold(0u64, |id, byte| (id << 8) | u64::from(*byte));
        put64(&mut out, i * 32, id);
        put64(&mut out, i * 32 + 8, if i == LOG_COUNT { rm } else { logs[i] });
        put64(&mut out, i * 32 + 16, if i == LOG_COUNT { PAGE as u64 } else { LOG_BYTES as u64 });
        out[i * 32 + 24] = 1;
        out[i * 32 + 25] = 1;
    }
    Ok(out)
}

/// Raw PTEs include the page table itself. Only the command header is ours;
/// the firmware initializes the status header. Head/tail live in BAR0 in v2.
pub fn initialize_shared(out: &mut [u8], base: u64) -> Result<()> {
    if out.len() != SHARED_BYTES { return Err(Error::Bounds); }
    address(base, out.len())?;
    out.fill(0);
    for page in 0..SHARED_BYTES / PAGE {
        put64(out, page * 8, base + (page * PAGE) as u64);
    }
    for (offset, value) in [(0, 2), (4, QUEUE_BYTES as u32), (8, PAGE as u32),
        (12, SLOTS), (16, PAGE as u32)] {
        put32(out, COMMAND + offset, value);
    }
    Ok(())
}

/// Strictly validate our supported geometry before trusting firmware offsets.
/// Minor revisions are compatible; unknown major revisions are not.
pub fn validate_status_header(bytes: &[u8]) -> Result<()> {
    if bytes.len() < 32 { return Err(Error::Bounds); }
    if read32(bytes, 0) & 0xffff != 2 { return Err(Error::Header); }
    for (offset, expected) in [(4, QUEUE_BYTES as u32), (8, PAGE as u32),
        (12, SLOTS), (16, PAGE as u32)] {
        if read32(bytes, offset) != expected { return Err(Error::Header); }
    }
    Ok(())
}

/// v2 uses wrapping monotonic counters, not modulo-slot indices. All 63 slots
/// can be occupied; a distance larger than capacity is corrupt state.
pub fn occupied(producer: u32, consumer: u32) -> Result<u32> {
    let count = producer.wrapping_sub(consumer);
    if count > SLOTS { return Err(Error::Counter); }
    Ok(count)
}
/// A core resume clears MMIO queue indices, but does not revoke published
/// slots. Only this known zero reset may use the last validated producer.
pub fn resumed_producer(observed: u32, cached: u32, consumer: u32, resuming: bool) -> Result<u32> {
    occupied(cached, consumer)?;
    if occupied(observed, consumer).is_ok() { return Ok(observed); }
    if resuming && observed == 0 { return Ok(cached); }
    Err(Error::Counter)
}

pub fn rm_arguments(shared: u64, monitor: u64, ucodes_radix: u64, ucodes_size: usize) -> Result<[u8; 184]> {
    address(shared, SHARED_BYTES)?;
    address(monitor, PAGE)?;
    address(ucodes_radix, PAGE)?;
    if ucodes_size == 0 || ucodes_size > 128 * 1024 * 1024 { return Err(Error::Bounds); }
    let mut out = [0; 184];
    put32(&mut out, 0, 0x20505347); // GSP_ARGUMENTS_MAGIC_VALUE
    out[4..6].copy_from_slice(&184u16.to_le_bytes());
    put64(&mut out, 8, 2); // STACK_IN_DMEM, no PM transition or paging
    put64(&mut out, 24, shared);
    put64(&mut out, 32, COMMAND as u64);
    put64(&mut out, 40, STATUS as u64);
    for (offset, value) in [(48, 24), (52, PAGE as u32), (56, 65536), (60, 4),
        (64, 12), (68, (SHARED_BYTES / PAGE) as u32)] {
        put32(&mut out, offset, value);
    }
    put64(&mut out, 136, monitor);
    put64(&mut out, 144, PAGE as u64);
    put64(&mut out, 152, ucodes_radix);
    put64(&mut out, 160, ucodes_size as u64);
    Ok(out)
}

/// GSP_INIT for our pinned x86-64 QEMU/KVM passthrough contract. These are
/// firmware capabilities, not an exported OS API or a Linux identity.
pub fn init_request(pci_id: u32, subsystem: u32, revision: u32, bdf: u64) -> [u8; PAGE] {
    let mut out = [0; PAGE];
    let mut offset = 64; // 24-byte MCTP/NVDM envelope + 40-byte GMC header
    for (key, value) in [(1, pci_id), (2, subsystem), (3, revision),
        (0x10, 0x88000), (0x11, 0x1000), (0x70, 1), (0x71, 0), (0x78, PAGE as u32)] {
        put64(&mut out, offset, (u64::from(value) << 32) | key);
        offset += 8;
    }
    for (key, value) in [(0x1020, bdf),
        (0x1000, 2), // FLR; directly attached to root port, no intervening bridge
        (0x1001, 2), // physical function passed through by hypervisor
        (0x1032, 0x0000_7fff_ffff_ffff)] { // four-level lower canonical VA limit
        put64(&mut out, offset, (1u64 << 32) | (2 << 28) | key); // SEQ64, one value
        put64(&mut out, offset + 8, value);
        offset += 16;
    }
    put64(&mut out, offset, (3u64 << 32) | 0x40); // OS_HYPERVISOR_KVM
    offset += 8;
    // Preserve guest PCI configuration when RM resets the GPU during init.
    // Registry names include their NUL in the NVKV ARRAY8 count; each value
    // must immediately follow its name (gmcapi_system_info.h wire contract).
    for name in [&b"RMSecBusResetEnable\0"[..], &b"RMForcePcieConfigSave\0"[..]] {
        put64(&mut out, offset, ((name.len() as u64) << 32) | (3 << 28) | 0x3070);
        offset += 8;
        out[offset..offset+name.len()].copy_from_slice(name);
        offset += name.len().next_multiple_of(8);
        put64(&mut out, offset, (1u64 << 32) | 0x3071);
        offset += 8;
    }
    // R615 keeps version-specific RM RPC disabled unless the host explicitly
    // opts in. This adapter is pinned to that firmware; unsolicited legacy
    // events remain disabled until their handlers are implemented.
    put64(&mut out, offset, (1u64 << 32) | 0x1110);
    offset += 8;
    put32(&mut out, 0, 0x4d435450);
    put32(&mut out, 4, offset as u32);
    put32(&mut out, 8, 0xc0000001); // SOM|EOM, MCTP v1
    put32(&mut out, 12, 0x2610de7e); // GMCAPI, NVIDIA, vendor PCI
    put32(&mut out, 16, (offset - 24) as u32);
    put32(&mut out, 24, 0x10001); // GSP_INIT
    put32(&mut out, 28, (offset - 64) as u32);
    put64(&mut out, 32, 1); // request sequence, matched on response
    put32(&mut out, 40, 48 * 1024); // bounded static-info response allocation
    out
}

/// Normal driver unload, with no PM transition or forced teardown flags.
/// This command is fire-and-forget; completion is the suspended mailbox bit.
pub fn suspend_request(sequence: u64) -> Result<[u8; PAGE]> {
    if sequence == 0 || sequence >> 63 != 0 { return Err(Error::Sequence); }
    let mut out = [0; PAGE];
    for (offset,value) in [(0,0x4d435450),(4,72),(8,0xc0000001),
        (12,0x2610de7e),(16,48),(24,0x10004),(28,8)] {
        put32(&mut out,offset,value);
    }
    put64(&mut out,32,sequence);
    Ok(out)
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
    if packet.len() < 144 { return Err(Error::Bounds); }
    for (offset, value) in [(0, 0x4d435450), (4, 144), (8, 0xc0000001),
        (12, 0x2610de7e), (16, 120), (20, 0), (24, 0x10003), (28, 80)] {
        if read32(packet, offset) != value { return Err(Error::Packet); }
    }
    if read32(packet, 36) & 0x80000000 == 0 { return Err(Error::Sequence); }
    if packet[40..64].iter().any(|v| *v != 0) { return Err(Error::Packet); }
    let p = &packet[64..144];
    if p[16..32].iter().chain(&p[68..80]).any(|v| *v != 0)
        || read32(p, 44) != u32::MAX || read32(p, 60) != 0x400
    { return Err(Error::Packet); }
    let h = HsBinary {
        imem: u64::from_le_bytes(p[..8].try_into().unwrap()),
        dmem: u64::from_le_bytes(p[8..16].try_into().unwrap()),
        code_va: read32(p, 32), code_pa: read32(p, 36), code_bytes: read32(p, 40),
        data_pa: read32(p, 48), data_bytes: read32(p, 52),
        signature: read32(p, 56), ucode: read32(p, 64),
    };
    if vram_limit == 0 || vram_limit > 1 << 40 || !(1..=16).contains(&h.ucode)
        || h.code_va & 255 != 0 || h.code_va > 0xffff00
    { return Err(Error::Address); }
    for (base, offset, local, size) in [(h.imem, h.code_va, h.code_pa, h.code_bytes),
        (h.dmem, 0, h.data_pa, h.data_bytes)] {
        if base == 0 || base & 255 != 0 || local & 255 != 0 || size == 0 || size & 255 != 0
            || local.checked_add(size).is_none_or(|end| end > 65536)
            || base.checked_add(u64::from(offset)).and_then(|v| v.checked_add(u64::from(size)))
                .is_none_or(|end| end > vram_limit)
        { return Err(Error::Address); }
    }
    if h.signature & 3 != 0 || h.signature < h.data_pa
        || h.signature.checked_add(384).is_none_or(|end| end > h.data_pa + h.data_bytes)
    { return Err(Error::Bounds); }
    Ok(h)
}
pub fn response(packet: &[u8], command: u32, sequence: u64) -> Result<Response<'_>> {
    if packet.len() < 64 { return Err(Error::Bounds); }
    let total = read32(packet, 4) as usize;
    if total < 64 || total > packet.len() { return Err(Error::Bounds); }
    if read32(packet, 0) != 0x4d435450 || read32(packet, 8) != 0xc0000001
        || read32(packet, 12) != 0x2610de7e || read32(packet, 20) != 0
        || read32(packet, 16) as usize != total - 24
        || read32(packet, 28) as usize != total - 64
        || packet[44..64].iter().any(|b| *b != 0)
        || command & 0xff000000 != 0
        || read32(packet, 24) != command | 0x01000000
    { return Err(Error::Packet); }
    if u64::from_le_bytes(packet[32..40].try_into().unwrap()) != sequence {
        return Err(Error::Sequence);
    }
    Ok(Response { status: read32(packet, 40), payload: &packet[64..total] })
}

/// Read BAR1's firmware-owned root from the R615 GMC static-config NVKV stream.
/// This reports an address, not authority to replace the root or its mappings.
/// Wire layout: NVIDIA MIT nvkv.h and gmcapi_gsp_config.h, NVGMC_SC_BAR1_PDE_BASE.
pub fn bar1_root(payload:&[u8],framebuffer_bytes:u64)->Result<Option<u64>> {
    if payload.len()%8!=0 {return Err(Error::Bounds);}
    let mut offset=0usize;let mut root=None;
    while offset<payload.len() {
        let instruction=u64::from_le_bytes(payload[offset..offset+8].try_into().unwrap());
        offset+=8;
        let opcode=(instruction>>28)&15;
        let key=(instruction&0xffff) as u32;
        let index=(instruction>>16)&0xfff;
        let count=(instruction>>32) as usize;
        let width=match opcode {0=>0,1|4=>4,2|5=>8,3=>1,_=>return Err(Error::Packet)};
        if opcode!=0 && count==0 {return Err(Error::Packet);}
        let bytes=count.checked_mul(width).ok_or(Error::Bounds)?;
        let padded=bytes.checked_add(7).ok_or(Error::Bounds)?&!7;
        let end=offset.checked_add(padded).filter(|end|*end<=payload.len()).ok_or(Error::Bounds)?;
        let keys=if opcode==1 || opcode==2 {count}else{1};
        if keys>65536 || key as usize+keys>65536 {return Err(Error::Packet);}
        if key<=0x1020 && 0x1020<(key as usize+keys) as u32 {
            if opcode!=2 || index!=0 || root.is_some() {return Err(Error::Packet);}
            let value_offset=offset+(0x1020-key) as usize*8;
            let value=u64::from_le_bytes(payload[value_offset..value_offset+8].try_into().unwrap());
            if value==0 || value&4095!=0 || value.checked_add(4096).is_none_or(|v|v>framebuffer_bytes) {
                return Err(Error::Bounds);
            }
            root=Some(value);
        }
        offset=end;
    }
    Ok(root)
}

/// Firmware owns the status header until it publishes compatible geometry.
/// Both elapsed time and read count are bounded, including a stalled clock.
pub fn wait_status_header(
    mut read: impl FnMut() -> Result<[u8; 32]>,
    mut now_ns: impl FnMut() -> u64,
    timeout_ns: u64,
    max_reads: usize,
) -> Result<()> {
    let start = now_ns();
    let mut previous = start;
    for _ in 0..max_reads {
        if validate_status_header(&read()?).is_ok() { return Ok(()); }
        let now = now_ns();
        if now < previous { return Err(Error::Clock); }
        previous = now;
        if now - start >= timeout_ns { return Err(Error::Timeout); }
        core::hint::spin_loop();
    }
    Err(Error::Timeout)
}

/// Legacy RM object RPC carried by the same queue, using NVDM type 0x25.
/// The wire protocol is private to the firmware adapter, not an OS ABI.
pub fn rm_request(function: u32, sequence: u32, payload: &[u8]) -> Result<[u8; PAGE]> {
    if sequence == 0 || payload.len() > PAGE - 56 { return Err(Error::Bounds); }
    let mut out = [0; PAGE];
    for (offset,value) in [(0,0x4d435450),(4,(56+payload.len()) as u32),
        (8,0xc0000001),(12,0x2510de7e),(16,(32+payload.len()) as u32),
        (24,0x03000000),(28,0x43505256),(32,(32+payload.len()) as u32),
        (36,function),(40,u32::MAX),(44,u32::MAX),(48,sequence)] {
        put32(&mut out,offset,value);
    }
    out[56..56+payload.len()].copy_from_slice(payload);
    Ok(out)
}
pub fn rm_alloc(sequence: u32, client: u32, parent: u32, object: u32, class: u32,
    parameters: &[u8]) -> Result<[u8; PAGE]> {
    if parameters.len() > PAGE - 88 { return Err(Error::Bounds); }
    let mut payload = [0; PAGE - 56];
    for (offset,value) in [(0,client),(4,parent),(8,object),(12,class),(20,parameters.len() as u32)] {
        put32(&mut payload,offset,value);
    }
    payload[32..32+parameters.len()].copy_from_slice(parameters);
    rm_request(103,sequence,&payload[..32+parameters.len()])
}
/// Import an owned contiguous coherent RAM extent for NISO display DMA.
/// R615 ALLOC_MEMORY v13_01 sends page numbers, not host virtual pointers.
pub fn rm_display_memory(sequence:u32,client:u32,device:u32,memory:u32,address_:u64,bytes:usize)->Result<[u8;PAGE]> {
    address(address_,bytes)?;
    if bytes==0 || bytes%PAGE!=0 || bytes>65536 {return Err(Error::Bounds);}
    let mut p=[0;64];
    for (o,v) in [(0,client),(4,device),(8,memory),(12,0x81),(16,0x101000),(40,1),(48,1<<16)] {put32(&mut p,o,v);}
    put64(&mut p,32,bytes as u64);put64(&mut p,56,address_>>12);
    rm_request(4,sequence,&p)
}
/// Register host-owned contiguous VRAM with GSP; this does not allocate from its private heap.
pub fn rm_scanout_memory(sequence:u32,client:u32,device:u32,memory:u32,base:u64,bytes:u64)->Result<[u8;PAGE]> {
    rm_vram_memory(sequence,client,device,memory,base,bytes,0)
}
/// ALLOC_MEMORY v13_01 format is the memory descriptor's PTE kind (R615 rpc.c).
pub fn rm_vram_memory(sequence:u32,client:u32,device:u32,memory:u32,base:u64,bytes:u64,kind:u8)->Result<[u8;PAGE]> {
    if kind!=0 && !matches!(kind,8|0xa..=0xe) {return Err(Error::Bounds);}
    if base&65535!=0 || bytes==0 || bytes&65535!=0 || base.checked_add(bytes).is_none_or(|end|end>1<<40) {return Err(Error::Bounds);}
    let mut p=[0;64];
    for (o,v) in [(0,client),(4,device),(8,memory),(12,0x82),(16,0x10200),(40,1),(48,1<<16)] {put32(&mut p,o,v);}
    put32(&mut p,24,u32::from(kind));
    put64(&mut p,32,bytes);put64(&mut p,56,base>>12);
    rm_request(4,sequence,&p)
}
pub fn rm_free(sequence: u32, client: u32, parent: u32, object: u32) -> Result<[u8; PAGE]> {
    let mut payload=[0;16];
    put32(&mut payload,0,client);put32(&mut payload,4,parent);put32(&mut payload,8,object);
    rm_request(10,sequence,&payload)
}
pub fn rm_response(packet: &[u8], function: u32, sequence: u32) -> Result<Response<'_>> {
    if packet.len() < 56 { return Err(Error::Bounds); }
    let total=read32(packet,4) as usize;
    if total<56 || total>packet.len() {return Err(Error::Bounds);}
    if read32(packet,0)!=0x4d435450 || read32(packet,8)!=0xc0000001
        || read32(packet,12)!=0x2510de7e || read32(packet,16) as usize!=total-24
        || read32(packet,20)!=0 || read32(packet,24)!=0x03000000
        || read32(packet,28)!=0x43505256 || read32(packet,32) as usize!=total-24
        || read32(packet,36)!=function || read32(packet,52)!=0
    {return Err(Error::Packet);}
    if read32(packet,48)!=sequence {return Err(Error::Sequence);}
    Ok(Response {status:read32(packet,40),payload:&packet[56..total]})
}

/// Match object identity and parameter size before trusting returned metadata.
pub fn rm_object_response<'a>(packet: &'a [u8], request: &[u8; PAGE]) -> Result<Response<'a>> {
    let function=read32(request,36);
    let reply=rm_response(packet,function,read32(request,48))?;
    if reply.status!=0 && reply.payload.is_empty() {return Ok(reply);}
    if function==4 {
        // ALLOC_MEMORY acknowledgement carries no object payload. Matching
        // function and sequence above binds it to this sole in-flight request.
        if !reply.payload.is_empty() {return Err(Error::Packet);}
        return Ok(reply);
    }
    let (identity,status_offset)=match function {
        103=>(16,16),10=>(12,12),76=>(12,12),
        _=>return Err(Error::Packet)
    };
    if reply.payload.len()<status_offset+4 || reply.payload[..identity]!=request[56..56+identity] {
        return Err(Error::Packet);
    }
    if function==103 && (reply.payload.len()<32 || read32(reply.payload,20)!=read32(request,76)
        || reply.payload.len()!=32+read32(request,76) as usize) {return Err(Error::Bounds);}
    if function==76 && (reply.payload.len()<40 || read32(reply.payload,16)!=read32(request,72)
        || reply.payload.len()!=40+read32(request,72) as usize) {return Err(Error::Bounds);}
    let object_status=read32(reply.payload,status_offset);
    Ok(Response {status:if reply.status!=0 {reply.status} else {object_status},payload:reply.payload})
}

pub fn rm_control(sequence:u32,client:u32,object:u32,command:u32,params:&[u8])->Result<[u8;PAGE]> {
    if params.len()>PAGE-96 {return Err(Error::Bounds);}
    let mut payload=[0;PAGE-56];
    for (offset,value) in [(0,client),(4,object),(8,command),(16,params.len() as u32)] {
        put32(&mut payload,offset,value);
    }
    payload[40..40+params.len()].copy_from_slice(params);
    rm_request(76,sequence,&payload[..40+params.len()])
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
    let mut request=rm_channel(sequence,client,group,channel,context,instance,userd,methods,method_bytes)?;
    let offset=88+20;let flags=read32(&request,offset);
    put32(&mut request,offset,flags&!(1<<7));
    Ok(request)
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
    address(instance,PAGE)?;address(userd,PAGE)?;address(methods,method_bytes)?;
    address(fifo,PAGE)?;
    if matches!(engine,ChannelEngine::VideoDecode(index) if index>=8) {return Err(Error::Packet);}
    if instance+PAGE as u64>1<<37 || userd+PAGE as u64>1<<37
        || instance==userd || method_bytes>1<<20 {
        return Err(Error::Address);
    }
    let mut p=[0;376];
    put64(&mut p,8,fifo); // GPU VA of the owned 512-entry ring
    put32(&mut p,16,512);
    put32(&mut p,20,(1<<21)|(1<<8)|(1<<5)|(1<<7)); // USERD index 1, kernel channel, deny physical CE
    put32(&mut p,24,context);put32(&mut p,136,engine.rm_type());put32(&mut p,144,1);
    put32(&mut p,252,0x16); // kernel-owned channel; both notifier types explicitly NONE
    for (offset,base,size,space,cache) in [(152,instance,4096,2,1),(200,instance,512,2,1),
        (176,userd,512,2,1),(224,methods,method_bytes as u64,1,0)] {
        put64(&mut p,offset,base);put64(&mut p,offset+8,size);
        put32(&mut p,offset+16,space);put32(&mut p,offset+20,cache);
    }
    rm_alloc(sequence,client,group,channel,0xc56f,&p)
}

/// NV_NVDEC_ALLOCATION_PARAMETERS from the pinned NVIDIA MIT RM ABI.
pub fn video_allocation(instance:u8)->Result<[u8;12]> {
    if instance>=8 {return Err(Error::Packet);}
    let mut params=[0;12];put32(&mut params,0,12);put32(&mut params,8,u32::from(instance));Ok(params)
}

/// Request contiguous, GPU-cacheable local memory with forced alignment.
#[cfg(test)]
pub fn vram_request(bytes:u64,alignment:u64)->Result<[u8;128]> {
    if bytes==0 || bytes&4095!=0 || alignment<4096 || !alignment.is_power_of_two() || bytes>1<<40 || alignment>1<<40 {
        return Err(Error::Address);
    }
    let mut out=[0;128];put32(&mut out,0,0x414c554d);
    put32(&mut out,8,0x100); // NVOS32_ALLOC_FLAGS_ALIGNMENT_FORCE
    put32(&mut out,24,0x10000000); // contiguous VIDMEM
    put32(&mut out,28,4); // GPU cacheable
    out[64..72].copy_from_slice(&bytes.to_le_bytes());
    out[72..80].copy_from_slice(&alignment.to_le_bytes());Ok(out)
}
/// Validate a local extent; callers must retain its corresponding RM handle.
pub fn vram_extent(parameters: &[u8], limit: u64, requested: u64) -> Result<(u64,u64)> {
    if parameters.len()!=128 {return Err(Error::Bounds);}
    let attr=read32(parameters,24);
    let size=u64::from_le_bytes(parameters[64..72].try_into().unwrap());
    let offset=u64::from_le_bytes(parameters[80..88].try_into().unwrap());
    if attr&(0xf<<25)!=2<<27 || requested==0 || size<requested || offset==0 || offset&4095!=0
        || offset.checked_add(size).is_none_or(|end|end>limit) {return Err(Error::Address);}
    Ok((offset,size))
}

/// Fixed-size GPU_GET_CLASSLIST_V2 response; bound the count before indexing.
pub fn class_supported(parameters:&[u8],class:u32)->Result<bool> {
    if parameters.len()!=804 {return Err(Error::Bounds);}
    let count=read32(parameters,0) as usize;
    if count>200 {return Err(Error::Bounds);}
    Ok((0..count).any(|i|read32(parameters,4+i*4)==class))
}

/// R615 INTERNAL_INTR_GET_KERNEL_TABLE: 128 padded 16-byte entries followed
/// by seven aligned subtree masks. Match the engine uniquely before routing.
pub fn notification_vector(parameters:&[u8],engine:u16)->Result<u32> {
    kernel_interrupt_vector(parameters,engine,12,Some(2))
}
/// Display uses its stall vector. Firmware may place it in a shared subtree,
/// so validate membership in the returned map rather than assume a category.
pub fn display_interrupt_vector(parameters:&[u8])->Result<u32> {
    kernel_interrupt_vector(parameters,2,8,None)
}
fn kernel_interrupt_vector(parameters:&[u8],engine:u16,field:usize,category:Option<usize>)->Result<u32> {
    if parameters.len()!=2112 {return Err(Error::Bounds);}
    let count=read32(parameters,0) as usize;
    if count>128 {return Err(Error::Bounds);}
    let mut found=None;
    for i in 0..count {
        let offset=4+i*16;
        if u16::from_le_bytes(parameters[offset..offset+2].try_into().unwrap())==engine {
            if found.replace(read32(parameters,offset+field)).is_some() {return Err(Error::Bounds);}
        }
    }
    let vector=found.ok_or(Error::Bounds)?;
    // GA106 exposes eight 32-bit leaf registers, two leaves per subtree.
    if vector>=256 {return Err(Error::Bounds);}
    let mut allowed=0u64;
    for i in 0..7 {
        let at=2056+i*8;
        let mask=u64::from_le_bytes(parameters[at..at+8].try_into().unwrap());
        if mask&!15!=0 {return Err(Error::Bounds);}
        if category.is_none_or(|selected|selected==i) {allowed|=mask;}
    }
    if allowed&(1u64<<(vector/64))==0 {return Err(Error::Bounds);}
    Ok(vector)
}

/// The stable GMC MMU_FAULT_QUEUED event has no payload and needs no reply.
/// It is admitted only by the caller's explicit fault-recovery transaction.
pub fn mmu_fault_queued(packet:&[u8])->Result<bool> {
    if packet.len()<64 {return Err(Error::Bounds);}
    if read32(packet,12)!=0x2610de7e {return Ok(false);}
    if read32(packet,0)!=0x4d435450 || read32(packet,4)!=64
        || read32(packet,8)!=0xc0000001 || read32(packet,16)!=40
        || read32(packet,20)!=0 || read32(packet,24)!=0x40001
        || read32(packet,28)!=0 || read32(packet,36)&0x80000000==0
        || packet[40..64].iter().any(|b|*b!=0) {return Err(Error::Packet);}
    Ok(true)
}

/// Copy only the bounded single-slot packet, rounded to the queue's u16 access
/// width. The producer/consumer indices still advance by one complete slot.
#[derive(Debug,PartialEq,Eq)]
pub enum TransferError<E> { Wire(Error), Access(E) }
fn packet_words(header:&[u8])->Result<usize> {
    let length=read32(header,4) as usize;
    if !(56..=PAGE).contains(&length) {return Err(Error::Bounds);}
    Ok(length.div_ceil(2))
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
const RPC_PAYLOAD:usize=PAGE-56;
pub fn control_records(parameter_bytes:usize)->Result<usize> {
    if parameter_bytes>CONTROL_MAX_PARAMETERS {return Err(Error::Bounds);}
    Ok((40+parameter_bytes).div_ceil(RPC_PAYLOAD))
}
pub fn control_record(sequence:u32,client:u32,object:u32,command:u32,
    parameters:&[u8],index:usize)->Result<[u8;PAGE]> {
    let count=control_records(parameters.len())?;
    if index>=count || sequence==0 || sequence.checked_add(count as u32).is_none() {
        return Err(Error::Sequence);
    }
    let offset=index*RPC_PAYLOAD;
    let bytes=(40+parameters.len()-offset).min(RPC_PAYLOAD);
    let mut payload=[0;RPC_PAYLOAD];
    if index==0 {
        for (at,value) in [(0,client),(4,object),(8,command),(16,parameters.len() as u32)] {
            put32(&mut payload,at,value);
        }
        payload[40..bytes].copy_from_slice(&parameters[..bytes-40]);
    } else {payload[..bytes].copy_from_slice(&parameters[offset-40..offset-40+bytes]);}
    let mut record=rm_request(if index==0 {76}else{71},sequence+index as u32,&payload[..bytes])?;
    if index!=0 {put32(&mut record,40,0);put32(&mut record,44,0);}
    Ok(record)
}

/// Assemble only the exact response to one outstanding control. An invalid
/// record poisons the exchange; partial output is never a successful result.
pub struct ControlReply {
    sequence:u32,identity:[u32;3],parameters:usize,index:usize,received:usize,terminal:bool,
}
#[derive(Debug,PartialEq,Eq)]
pub enum ControlProgress {More,Complete,Rejected(u32)}
impl ControlReply {
    pub fn new(sequence:u32,client:u32,object:u32,command:u32,parameters:usize)->Result<Self> {
        let count=control_records(parameters)?;
        if sequence==0 || sequence.checked_add(count as u32).is_none() {return Err(Error::Sequence);}
        Ok(Self {sequence,identity:[client,object,command],parameters,index:0,received:0,terminal:false})
    }
    pub fn accept(&mut self,packet:&[u8],output:&mut [u8])->Result<ControlProgress> {
        if self.terminal {return Err(Error::Sequence);}
        self.terminal=true;
        if output.len()!=self.parameters {return Err(Error::Bounds);}
        let response=rm_response(packet,if self.index==0 {76}else{71},self.sequence+self.index as u32)?;
        if response.status!=0 {return Ok(ControlProgress::Rejected(response.status));}
        let mut payload=response.payload;
        if self.index==0 {
            if payload.len()<40 {return Err(Error::Bounds);}
            for (i,value) in self.identity.iter().enumerate() {
                if read32(payload,i*4)!=*value {return Err(Error::Packet);}
            }
            if read32(payload,16) as usize!=self.parameters {return Err(Error::Bounds);}
            let status=read32(payload,12);
            if status!=0 {return Ok(ControlProgress::Rejected(status));}
            payload=&payload[40..];
        }
        let expected=(self.parameters-self.received).min(if self.index==0 {RPC_PAYLOAD-40}else{RPC_PAYLOAD});
        if payload.len()!=expected {return Err(Error::Bounds);}
        output[self.received..self.received+expected].copy_from_slice(payload);
        self.received+=expected;self.index+=1;
        if self.received==self.parameters {Ok(ControlProgress::Complete)}
        else {self.terminal=false;Ok(ControlProgress::More)}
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
    if pci_id&65535!=0x10de || pci_id>>16==0 || pci_id>>16==65535 || revision>255
        || address[0]>65535 || address[1]>255 || address[2]>31 || address[3]>7 {return Err(Error::Packet);}
    if classes.len()!=804 || read32(classes,0)>200 {return Err(Error::Bounds);}
    let chipset=(boot0>>20)&0x1ff;
    if chipset==0 || chipset==0x1ff {return Err(Error::Packet);}
    // Class IDs are hardware ABI constants from Mesa 26.2.6 NVIDIA headers.
    let hardware:[&[u32];6]=[
        &[0x85b5,0x90b5,0xa0b5,0xb0b5,0xc0b5,0xc1b5,0xc3b5,0xc5b5,0xc6b5,0xc7b5,0xc8b5,0xc9b5,0xcab5],
        &[0x902d],
        &[0x9097,0x9197,0x9297,0xa097,0xa197,0xa297,0xb097,0xb197,0xc097,0xc197,0xc397,0xc597,0xc697,0xc797,0xc997,0xcb97,0xcd97,0xce97],
        &[0xa040,0xa140],
        &[0x85c0,0x90c0,0x91c0,0xa0c0,0xa1c0,0xb0c0,0xb1c0,0xc0c0,0xc1c0,0xc3c0,0xc5c0,0xc6c0,0xc7c0,0xc9c0,0xcbc0,0xcdc0,0xcec0],
        &[0x826f,0x866f,0x906f,0xa06f,0xa16f,0xa26f,0xb06f,0xc06f,0xc36f,0xc46f,0xc56f,0xc76f,0xc86f,0xc96f,0xca6f],
    ];
    let mut selected=[0;6];
    for i in 0..read32(classes,0) as usize {
        let class=read32(classes,4+i*4);
        for (slot,known) in hardware.iter().enumerate() {
            if known.contains(&class) {selected[slot]=selected[slot].max(class);}
        }
    }
    if selected[2]==0 || selected[5]==0 {return Err(Error::Packet);}
    Ok(RenderIdentity {chipset,device_id:pci_id>>16,revision,domain:address[0],bus:address[1],device:address[2],function:address[3],classes:selected})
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
const RENDER_MEMORY_INDICES:[u32;4]=[7,9,0x16,0x0a];
pub fn render_memory_request()->[u8;1028] {
    let mut out=[0;1028];put32(&mut out,0,4);
    for (i,index) in RENDER_MEMORY_INDICES.iter().enumerate() {put32(&mut out,4+i*8,*index);}
    out
}
pub fn render_memory(reply:&[u8])->Result<RenderMemory> {
    if reply.len()!=1028 {return Err(Error::Bounds);}
    if read32(reply,0)!=4 {return Err(Error::Packet);}
    let mut v=[0u64;4];
    for (i,index) in RENDER_MEMORY_INDICES.iter().enumerate() {
        if read32(reply,4+i*8)!=*index {return Err(Error::Packet);}
        v[i]=u64::from(read32(reply,8+i*8))*1024;
    }
    if v[0]==0 || v[1]==0 || v[1]>v[0] || v[2]>v[1] || v[3]>v[0] {return Err(Error::Packet);}
    Ok(RenderMemory {physical:v[0],heap:v[1],free:v[2],mappable:v[3]})
}
const RENDER_INFO_INDICES:[u32;3]=[0x0c,0x20,0x0d];
pub fn render_info_request()->[u8;528] {
    let mut out=[0;528];put32(&mut out,0,RENDER_INFO_INDICES.len() as u32);
    for (i,index) in RENDER_INFO_INDICES.iter().enumerate() {put32(&mut out,4+i*8,*index);}
    out
}
pub fn render_gpc_mask(reply:&[u8])->Result<u32> {
    if reply.len()!=24 {return Err(Error::Bounds);}
    if reply[..16].iter().any(|b|*b!=0) || read32(reply,16)==0 {return Err(Error::Packet);}
    Ok(read32(reply,16))
}
pub fn render_tpc_mask(gpc:u32,reply:&[u8])->Result<u32> {
    if reply.len()!=24 {return Err(Error::Bounds);}
    if reply[..16].iter().any(|b|*b!=0) || read32(reply,16)!=gpc || read32(reply,20)==0 {return Err(Error::Packet);}
    Ok(read32(reply,20))
}
pub fn render_info(name:&[u8],info:&[u8],gpc_mask:u32,tpc_masks:&[u32;32])->Result<RenderInfo> {
    if name.len()!=68 || info.len()!=528 {return Err(Error::Bounds);}
    if read32(name,0)!=0 || read32(info,0)!=3 {return Err(Error::Packet);}
    let mut values=[0u32;3];
    for (i,index) in RENDER_INFO_INDICES.iter().enumerate() {
        if read32(info,4+i*8)!=*index {return Err(Error::Packet);}
        values[i]=read32(info,8+i*8);
    }
    // Modern RM SM versions encode major in bits 15:8 and minor in 7:0.
    // Reject older encodings rather than silently identifying a wrong ISA.
    let major=values[0]>>8;let minor=values[0]&255;
    if !(5..=25).contains(&major) || minor>9 || major*10+minor>255
        || values[1]==0 || values[1]>u8::MAX as u32
        || values[2]==0 || values[2]>u8::MAX as u32 {return Err(Error::Packet);}
    let gpc_count=gpc_mask.count_ones();
    if gpc_count==0 {return Err(Error::Packet);}
    let mut tpc_count=0;
    for (gpc,mask) in tpc_masks.iter().enumerate() {
        if (gpc_mask&(1<<gpc)!=0)!=(*mask!=0) {return Err(Error::Packet);}
        tpc_count+=mask.count_ones();
    }
    let bytes=&name[4..];
    let end=bytes.iter().position(|v|*v==0).ok_or(Error::Packet)?;
    if end==0 || !bytes[..end].iter().all(|v|(32..127).contains(v)) {return Err(Error::Packet);}
    let mut name=[0;64];name[..end].copy_from_slice(&bytes[..end]);
    Ok(RenderInfo {name,sm:major*10+minor,tpc_count,mp_per_tpc:values[1],max_warps_per_mp:values[2],gpc_count,identity:RenderIdentity::default(),memory:RenderMemory::default(),native_heap:0,compression:RenderCompression::default()})
}

/// R615 GPU_GET_ENGINE_PARTNERLIST for the GR0 runqueue of our channel class.
/// The returned copy engine ordinal is allocation authority only after the
/// firmware exchange authenticates this response; no fixed CE instance is used.
pub fn gr_copy_partner_request(channel_class:u32)->[u8;144] {
    let mut out=[0;144];put32(&mut out,0,1);put32(&mut out,4,channel_class);out
}
pub fn gr_copy_partner(channel_class:u32,reply:&[u8])->Result<Option<u32>> {
    if reply.len()!=144 {return Err(Error::Bounds);}
    if read32(reply,0)!=1 || read32(reply,4)!=channel_class || read32(reply,8)!=0 {return Err(Error::Packet);}
    let count=read32(reply,12) as usize;
    if count>32 {return Err(Error::Bounds);}
    let mut selected=None;
    for i in 0..count {
        let engine=read32(reply,16+i*4);
        // COPY0..9 and COPY10..19 are noncontiguous in cl2080_notification.h.
        if (9..=18).contains(&engine) || (0x34..=0x3d).contains(&engine) {
            selected=Some(selected.map_or(engine,|old:u32|old.min(engine)));
        }
    }
    Ok(selected)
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
    if reply.len()!=MEMSYS_STATIC_CONFIG_BYTES {return Err(Error::Bounds);}
    if [0,1,2,3,4,5,6,16].into_iter().any(|i|reply[i]>1) {return Err(Error::Packet);}
    let mode=u32::from(reply[0])|(u32::from(reply[1])<<1)|(u32::from(reply[2])<<2);
    let page_size=read32(reply,20);let page_shift=read32(reply,24);
    if page_size==0 {
        if mode!=0 || page_shift!=0 {return Err(Error::Packet);}
    } else if !(12..=30).contains(&page_shift) || page_size!=1u32<<page_shift {return Err(Error::Packet);}
    let ltc_count=read32(reply,32);let lts_per_ltc=read32(reply,36);
    if ltc_count>256 || lts_per_ltc>256 || (mode!=0 && (ltc_count==0 || lts_per_ltc==0)) {return Err(Error::Packet);}
    Ok(RenderCompression {mode,flags:u32::from(reply[3])|(u32::from(reply[4])<<1)|
        (u32::from(reply[5])<<2)|(u32::from(reply[6])<<3)|(u32::from(reply[16])<<4),
        page_size,page_shift,ltc_count,lts_per_ltc,ram_type:read32(reply,28),reserved:0,
        l2_cache_bytes:u64::from_le_bytes(reply[8..16].try_into().unwrap())})
}

/// NIL block-linear mode packs y_log2 at 4 and z_log2 at 8; each is 0..5.
/// Layout is consumed by image commands, while allocation owns kind/tag policy.
pub fn compressed_layout(kind:u8,tile_mode:u16)->bool {
    matches!(kind,8|0xa..=0xe) && tile_mode&!0x770==0 && ((tile_mode>>4)&7)<=5 && (tile_mode>>8)<=5
}
