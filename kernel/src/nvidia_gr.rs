//! Original GR packet encoders from NVIDIA MIT R615 class definitions.
//! Memory ownership, channel initialization and completion waits belong to the caller.
#![forbid(unsafe_code)]

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Class { Graphics, Compute }
impl Class {
    pub const fn id(self)->u32 {match self {Self::Graphics=>0xc797,Self::Compute=>0xc7c0}}
}
#[derive(Debug,PartialEq,Eq)]
pub enum Error {Class,Address}
fn header(method:u32,count:u32)->u32 {(1<<29)|(count<<16)|(method>>2)}

pub struct Packet {words:[u32;8],len:usize}
impl Packet {pub fn words(&self)->&[u32] {&self.words[..self.len]}}
/// Bind a queried object and release a single, system-visible 32-bit semaphore.
/// Use NVK's engine subchannels: graphics 0, compute 1.
/// GR semaphore addresses have only eight upper bits (unlike CE's seventeen).
pub fn release(class:Class,class_engine:u32,address:u64,value:u32)->Result<Packet,Error> {
    if class_engine&0xffff!=class.id() || class_engine>>16>=31 {return Err(Error::Class);}
    if address==0 || address&3!=0 || address.checked_add(4).is_none_or(|end|end>1<<40) {
        return Err(Error::Address);
    }
    Ok(Packet {len:match class {Class::Graphics=>7,Class::Compute=>8},words:match class {
        Class::Graphics=>[header(0,1),class_engine,header(0x1b00,4),
            (address>>32) as u32,address as u32,value,
            (1<<28)|(15<<12)|(1<<4),0], // one word, preceding writes, system flush
        Class::Compute=>[header(0,1)|(1<<13),class_engine,header(0x158,5)|(1<<13),
            value,0,address as u32,(address>>32) as u32,1<<3], // release, one word, system flush
    }})
}

/// Wake only after all participating engines released their existing fences.
/// Host acquires gate the FIFO non-stall interrupt, not resource reuse: the CPU
/// still validates the fences and FIFO drain. No notifier storage is needed.
pub struct WakePacket {words:[u32;17],len:usize}
impl WakePacket {pub fn words(&self)->&[u32] {&self.words[..self.len]}}
pub fn completion_wake(fence:u64,value:u32,compute:bool,copy:bool)->Result<WakePacket,Error> {
    if value==0 || fence==0 || fence&3!=0 || fence.checked_add(12).is_none_or(|e|e>1<<40) {return Err(Error::Address);}
    let mut packet=WakePacket {words:[0;17],len:0};
    for offset in [Some(0),compute.then_some(4),copy.then_some(8)].into_iter().flatten() {
        let address=fence+offset;let at=packet.len;
        packet.words[at..at+5].copy_from_slice(&[header(0x10,4),(address>>32) as u32,address as u32,value,1]);
        packet.len+=5;
    }
    let at=packet.len;
    packet.words[at..at+2].copy_from_slice(&[header(0x20,1),0]);
    packet.len+=2;Ok(packet)
}

/// R615 STATIC_GR_GET_CONTEXT_BUFFERS_INFO: 8 engines, 26 size/alignment pairs.
/// Selected engine must match the channel's RM engine, independently of class.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Requirement {pub size:u64,pub alignment:u64,pub allocation:u64}
pub fn requirement(info:&[u8],engine:usize,property:usize)->Result<Option<Requirement>,Error> {
    if info.len()!=1664 || engine>=8 || property>=26 {return Err(Error::Address);}
    let offset=(engine*26+property)*8;
    let size=u32::from_le_bytes(info[offset..offset+4].try_into().unwrap()) as u64;
    if size==0 {return Ok(None);}
    let alignment=u32::from_le_bytes(info[offset+4..offset+8].try_into().unwrap()) as u64;
    if !alignment.is_power_of_two() || alignment>1<<32 || size>128<<20 {return Err(Error::Address);}
    Ok(Some(Requirement {size,alignment:alignment.max(4096),allocation:(size+4095)&!4095}))
}

/// Describe owned coherent RAM, with GPU caching disabled. Ownership must be
/// retained separately; an encoded numeric address alone is not a capability.
pub fn promote_entry(id:u16,physical:u64,virtual_address:u64,requirement:Requirement,
    initialize:bool)->Result<[u8;32],Error> {
    let r=requirement;
    if id>12 || r.size==0 || r.allocation!=r.size.checked_add(4095).ok_or(Error::Address)?&!4095
        || !r.alignment.is_power_of_two() || r.alignment<4096
        || physical==0 || virtual_address==0 || (physical|virtual_address)&(r.alignment-1)!=0
        || physical.checked_add(r.allocation).is_none_or(|end|end>1<<40)
        || virtual_address.checked_add(r.allocation).is_none_or(|end|end>1<<40) {return Err(Error::Address);}
    let mut out=[0u8;32];
    out[..8].copy_from_slice(&physical.to_le_bytes());
    out[8..16].copy_from_slice(&virtual_address.to_le_bytes());
    out[16..24].copy_from_slice(&r.size.to_le_bytes());
    out[24..28].copy_from_slice(&5u32.to_le_bytes());
    out[28..30].copy_from_slice(&id.to_le_bytes());out[30]=u8::from(initialize);
    Ok(out)
}

/// Launch a resident QMD 3.0 on an initialized Ampere compute channel. QMD
/// storage is 256-byte aligned and must remain immutable/owned until completion.
/// This packet does not wait: several launches may precede one batch completion.
pub fn compute_dispatch(class_engine:u32,qmd:u64,bytes:usize)->Result<[u32;5],Error> {
    if class_engine&0xffff!=Class::Compute.id() || class_engine>>16>=31 {return Err(Error::Class);}
    // SEND_PCAS_A carries a 32-bit address shifted by eight, independently of
    // the 49-bit program/data addresses stored inside the QMD.
    if bytes!=256 || qmd==0 || qmd&255!=0 || qmd.checked_add(256).is_none_or(|end|end>1<<40) {
        return Err(Error::Address);
    }
    Ok([header(0,1)|(1<<13),class_engine,
        header(0x2b4,1)|(1<<13),(qmd>>8) as u32,
        (4<<29)|(3<<16)|(1<<13)|(0x2c0>>2)]) // immediate INVALIDATE_COPY_SCHEDULE
}

/// End a compute batch: wait for prior shader work, then release a system-visible
/// fence. A front-end semaphore alone is insufficient proof of shader completion.
pub fn compute_completion(class_engine:u32,address:u64,value:u32)->Result<[u32;10],Error> {
    let release=release(Class::Compute,class_engine,address,value)?;
    let words=release.words();
    Ok([words[0],words[1],header(0x110,1)|(1<<13),0,
        words[2],words[3],words[4],words[5],words[6],words[7]])
}

/// A context allocation inside a caller-reserved GPU VA arena. The native
/// owner supplies physical memory later; this plan conveys no DMA authority.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct ContextRegion {
    pub id:u16,pub initialize:bool,pub va:u64,pub requirement:Requirement,
}
/// WFI-preempted GR contexts need these firmware-described buffers. Validate
/// the complete layout before allocating or publishing any physical backing.
pub fn context_layout(info:&[u8],engine:usize,base:u64,limit:u64)
    ->Result<[Option<ContextRegion>;8],Error> {
    if base==0 || base&4095!=0 || limit&4095!=0 || base>=limit || limit>1<<40 {
        return Err(Error::Address);
    }
    let mut result=[None;8];let mut va=base;let mut count=0;
    // SDK FIFO property IDs -> PROMOTE_CTX buffer IDs. Optional preemption
    // buffers are absent because these channels use WFI preemption.
    for (slot,(property,id,initialize)) in [(0,0,true),(16,2,true),(17,3,false),
        (18,4,false),(19,5,false),(20,6,false),(23,9,false),(24,10,true)].into_iter().enumerate() {
        let Some(r)=requirement(info,engine,property)? else {continue;};
        va=va.checked_add(r.alignment-1).ok_or(Error::Address)?&!(r.alignment-1);
        let end=va.checked_add(r.allocation).filter(|&end|end<=limit).ok_or(Error::Address)?;
        result[slot]=Some(ContextRegion {id,initialize,va,requirement:r});
        va=end;count+=1;
    }
    if count==0 {return Err(Error::Address);}
    Ok(result)
}

/// Generic-pointer windows use only virtual address space. Reserve a whole
/// 32-bit offset range for each, conservatively larger than Ampere's shared
/// storage. This is a native allocation policy, not a physical memory size.
#[derive(Clone,Copy,Debug)]
pub struct ComputeWindows {pub shared:u64,pub local:u64}
impl ComputeWindows {
    pub const BYTES:u64=1<<32;
    pub fn validate(self)->Result<(),Error> {
        for base in [self.shared,self.local] {
            if base==0 || base&(Self::BYTES-1)!=0 || base.checked_add(Self::BYTES).is_none_or(|end|end>1<<49) {
                return Err(Error::Address);
            }
        }
        if self.shared==self.local {return Err(Error::Address);}
        Ok(())
    }
}
/// Initialize C7C0 windows and invalidate its dispatch/descriptor caches.
/// The caller must reserve both ranges before accepting any GPU mappings.
/// Register offsets are from the C7C0 class, including sampler cache 0x1424
/// (older compute classes use a different offset).
pub fn compute_initialize(class_engine:u32,windows:ComputeWindows)->Result<[u32;14],Error> {
    if class_engine&0xffff!=Class::Compute.id() || class_engine>>16>=31 {return Err(Error::Class);}
    windows.validate()?;
    Ok([header(0,1)|(1<<13),class_engine,
        header(0x2a0,2)|(1<<13),(windows.shared>>32) as u32,windows.shared as u32,
        header(0x7b0,2)|(1<<13),(windows.local>>32) as u32,windows.local as u32,
        header(0x298,1)|(1<<13),0,
        header(0x1424,1)|(1<<13),0,
        header(0x244,1)|(1<<13),0])
}

/// Queue state is initialized once. Rebinding the compute object between a
/// dispatch and its completion is unnecessary; subsequent batches preserve it.
pub struct ComputePacket {words:[u32;30],len:usize}
impl ComputePacket {pub fn words(&self)->&[u32] {&self.words[..self.len]}}
pub fn compute_batch(class_engine:u32,initialize:Option<ComputeWindows>,qmd:Option<u64>,
    fence:u64,value:u32)->Result<ComputePacket,Error> {
    let mut packet=ComputePacket {words:[0;30],len:0};
    if let Some(windows)=initialize {
        let init=compute_initialize(class_engine,windows)?;
        packet.words[..14].copy_from_slice(&init);packet.len=14;
    }
    if let Some(address)=qmd {
        let dispatch=compute_dispatch(class_engine,address,256)?;
        packet.words[packet.len..packet.len+3].copy_from_slice(&dispatch[2..]);packet.len+=3;
    }
    let completion=compute_completion(class_engine,fence,value)?;
    packet.words[packet.len..packet.len+8].copy_from_slice(&completion[2..]);packet.len+=8;
    Ok(packet)
}

/// Attach an independently observable, system-visible grid completion to a
/// NAK QMD 3.0 before publication. Hardware facts: NVIDIA MIT clc6c0qmd.h.
/// This does not replace FIFO ownership/drain or authorize arbitrary memory.
pub fn qmd3_release(qmd:&mut [u8],address:u64,value:u32)->Result<(),Error> {
    if qmd.len()!=256 || address==0 || address&3!=0 || address.checked_add(4).is_none_or(|end|end>1<<40) {
        return Err(Error::Address);
    }
    let read=|word:usize|u32::from_le_bytes(qmd[word*4..word*4+4].try_into().unwrap());
    if read(18)&255!=0x30 || (24..28).any(|word|read(word)!=0) {return Err(Error::Address);}
    let cwd=(read(11)&!(3<<16))|(1<<16); // CWD L1_SYSMEMBAR
    for (word,data) in [(11,cwd),(24,address as u32),
        (25,((address>>32) as u32)|(1<<19)|(1<<23)|(1<<30)), // FE_SYSMEMBAR, enable, one word
        (26,value),(27,0)] {
        qmd[word*4..word*4+4].copy_from_slice(&data.to_le_bytes());
    }
    Ok(())
}

/// Expand the raw main-image requirement by firmware-described per-VEID
/// headers. STATIC_GR_GET_CONTEXT_BUFFERS_INFO excludes these trailing pages.
/// NVIDIA R615 kgraphicsGetMainCtxBufferSize specifies one 4 KiB page each.
/// Validate before changing the caller's private planning copy.
pub fn include_subcontext_headers(info:&mut [u8],pdb:&[u8],count:u32,engine:usize)->Result<(),Error> {
    if info.len()!=1664 || pdb.len()!=8 || engine>=8 || pdb[engine]>1 {
        return Err(Error::Address);
    }
    if pdb[engine]==0 {return Ok(());}
    if count==0 {return Err(Error::Address);}
    let main=requirement(info,engine,0)?.ok_or(Error::Address)?;
    let size=main.allocation.checked_add(u64::from(count)*4096).filter(|&n|n<=128<<20).ok_or(Error::Address)?;
    let offset=engine*26*8;
    info[offset..offset+4].copy_from_slice(&(size as u32).to_le_bytes());
    Ok(())
}

/// A range in an already-owned, GPU-visible command allocation. The queue owner
/// must retain the backing and its mapping until completion AND FIFO drain.
#[derive(Clone,Copy,Debug)]
pub struct Push {pub address:u64,pub bytes:u32,pub incomplete:bool,pub no_prefetch:bool}
impl Push {
    pub fn entry(self)->Result<[u32;2],Error> {
        if self.bytes==0 || self.bytes&3!=0 || self.bytes/4 >= 1<<21
            || self.address==0 || self.address&3!=0
            || self.address.checked_add(u64::from(self.bytes)).is_none_or(|end|end>1<<40) {
            return Err(Error::Address);
        }
        // NVIDIA GP_ENTRY length is in dwords; SYNC_WAIT prevents prefetch.
        Ok([self.address as u32, (self.address>>32) as u32
            | ((self.bytes/4)<<10) | (u32::from(self.no_prefetch)<<31)])
    }
}
/// Encode one atomic publication into an empty 512-entry ring. One slot stays
/// unused to distinguish full from empty. An incomplete method cannot straddle
/// submissions, and validation never partially overwrites the output.
pub fn fifo_batch(pushes:&[Push],completion:Push,put:u32,out:&mut [[u32;2]])->Result<u32,Error> {
    if put>=512 || pushes.len()>510 || out.len()!=pushes.len()+1
        || pushes.last().is_some_and(|p|p.incomplete) || completion.incomplete {return Err(Error::Address);}
    for push in pushes {push.entry()?;}
    completion.entry()?;
    for (entry,push) in out.iter_mut().zip(pushes.iter().chain(core::iter::once(&completion))) {
        *entry=push.entry()?;
    }
    Ok((put+out.len() as u32)%512)
}

/// GPU-only scratch has no CPU aliases after initialization. Physical access
/// remains uncached, matching RM initialization policy; the GPU VA uses VRAM.
pub fn scratch_vram_entry(id:u16,physical:u64,va:u64,r:Requirement)->Result<[u8;32],Error> {
    if !(3..=6).contains(&id) || physical.checked_add(r.allocation).is_none_or(|end|end>1<<37) {
        return Err(Error::Address);
    }
    let mut entry=promote_entry(id,physical,va,r,false)?;
    entry[24..28].copy_from_slice(&4u32.to_le_bytes());
    Ok(entry)
}

/// Validate a complete graphics scratch placement before constructing any PTE.
/// Empty placement is reserved for callers explicitly choosing the RAM path.
pub fn validate_scratch(layout:&[Option<ContextRegion>;8],scratch:&[(u16,u64,u64)])->Result<(),Error> {
    for (i,&(id,physical,bytes)) in scratch.iter().enumerate() {
        let region=layout.iter().flatten().find(|r|r.id==id).ok_or(Error::Address)?;
        if !(3..=6).contains(&id) || scratch[..i].iter().any(|r|r.0==id)
            || physical==0 || physical&65535!=0 || physical&(region.requirement.alignment-1)!=0
            || bytes<region.requirement.allocation || bytes&65535!=0
            || physical.checked_add(bytes).is_none_or(|end|end>1<<37) {
            return Err(Error::Address);
        }
    }
    if layout.iter().flatten().any(|r|(3..=6).contains(&r.id) && !scratch.iter().any(|s|s.0==r.id)) {
        return Err(Error::Address);
    }
    // Distinct IDs cannot alias physical scratch allocations.
    for (i,&(_,physical,bytes)) in scratch.iter().enumerate() {
        if scratch[..i].iter().any(|&(_,at,len)|physical<at+len && at<physical+bytes) {return Err(Error::Address);}
    }
    Ok(())
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ContextPlacement {Ram,Vram(u64)}
pub fn context_placement(id:u16,scratch:&[(u16,u64,u64)])->ContextPlacement {
    match scratch.iter().find(|s|s.0==id) {
        Some(&(_,physical,_))=>ContextPlacement::Vram(physical),
        None=>ContextPlacement::Ram,
    }
}

/// Serialized PRAMIN initialization. Each clear operation is bounded by one
/// 64 KiB aperture and must zero/read back exactly the requested byte count.
pub trait VramClearIo {
    type Error;
    fn invalid()->Self::Error;
    fn read_window(&mut self)->Result<u32,Self::Error>;
    fn write_window(&mut self,value:u32)->Result<(),Self::Error>;
    fn clear_window(&mut self,bytes:usize)->Result<(),Self::Error>;
}

/// Serialized read access to firmware-provided table storage. Reading an
/// address does not grant authority to modify its contents or GPU mappings.
pub trait VramReadIo {
    type Error;
    fn invalid()->Self::Error;
    fn read_window(&mut self)->Result<u32,Self::Error>;
    fn write_window(&mut self,value:u32)->Result<(),Self::Error>;
    fn read_words(&mut self,offset:usize,out:&mut [u32])->Result<(),Self::Error>;
}
pub fn read_vram_words<T:VramReadIo>(io:&mut T,address:u64,out:&mut [u32])->Result<(),T::Error> {
    let bytes=(out.len() as u64).checked_mul(4).ok_or_else(T::invalid)?;
    if address==0 || address&3!=0 || bytes==0
        || address.checked_add(bytes).is_none_or(|end|end>1<<37) {return Err(T::invalid());}
    let saved=io.read_window()?;
    let result=(|| {
        let mut done=0;
        while done<out.len() {
            let current=address+done as u64*4;
            let window=(saved&0xfc000000)|((current>>16) as u32);
            io.write_window(window)?;
            if io.read_window()?!=window {return Err(T::invalid());}
            let within=(current&65535) as usize;
            let count=(out.len()-done).min((65536-within)/4);
            io.read_words(within,&mut out[done..done+count])?;
            done+=count;
        }
        Ok(())
    })();
    io.write_window(saved)?;
    if io.read_window()?!=saved {return Err(T::invalid());}
    result
}
pub fn clear_vram_range<T:VramClearIo>(io:&mut T,address:u64,bytes:u64)->Result<(),T::Error> {
    if address==0 || address&65535!=0 || bytes==0 || bytes&3!=0
        || address.checked_add(bytes).is_none_or(|end|end>1<<37) {return Err(T::invalid());}
    let saved=io.read_window()?;
    let result=(|| {
        let mut offset=0;
        while offset<bytes {
            let window=(saved&0xfc000000)|(((address+offset)>>16) as u32);
            io.write_window(window)?;
            if io.read_window()?!=window {return Err(T::invalid());}
            let count=(bytes-offset).min(65536) as usize;
            io.clear_window(count)?;
            offset+=count as u64;
        }
        Ok(())
    })();
    // A failed selection/readback/clear still restores the original mapping.
    io.write_window(saved)?;
    if io.read_window()?!=saved {return Err(T::invalid());}
    result
}

/// Software retains descriptors until completion; one of 512 entries stays
/// unused. Absolute cursors never wrap, unlike the hardware's nine-bit GET.
pub fn fifo_capacity(produced:u64,retired:u64,entries:usize)->Result<bool,Error> {
    if entries==0 || entries>511 || retired>produced || produced-retired>511 {
        return Err(Error::Address);
    }
    Ok(entries as u64<=511-(produced-retired))
}
/// GET is a fresh ordered MMIO observation, sampled after this retirement
/// cursor was established. At most 511 unretired entries disambiguate wrap.
/// A boundary already passed is complete even if GET is no longer equal to it.
pub fn fifo_passed(produced:u64,retired:u64,boundary:u64,get:u32)->Result<bool,Error> {
    if get>=512 || retired>boundary || boundary>produced || produced-retired>511 {
        return Err(Error::Address);
    }
    let distance=(u64::from(get)+512-retired%512)%512;
    if distance>produced-retired {return Err(Error::Address);}
    Ok(distance>=boundary-retired)
}
