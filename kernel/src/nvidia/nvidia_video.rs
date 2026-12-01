//! Native NVDEC channel completion. NVIDIA MIT NVC56F host method ABI.
#![forbid(unsafe_code)]

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Error { Class, Address }

/// Bind the decoder and release a host semaphore with RELEASE_WFI enabled.
/// This orders completion after the channel's engine work, including empty
/// submissions. Decode completion still needs qualification with real frames.
/// The caller retains all command and resource backing through completion.
pub fn release(class_engine:u32,address:u64,value:u32)->Result<[u32;8],Error> {
    if ![0xc5b0,0xc6b0,0xc7b0,0xc9b0].contains(&(class_engine&0xffff)) || class_engine>>16>=31 {
        return Err(Error::Class);
    }
    // NVC56F SEM_ADDR_HI carries eight upper address bits.
    if address==0 || address&3!=0 || address.checked_add(4).is_none_or(|end|end>1<<40) {
        return Err(Error::Address);
    }
    let header=|method:u32,count:u32| (1<<29)|(count<<16)|(4<<13)|(method>>2);
    Ok([header(0,1),class_engine,header(0x5c,5),address as u32,(address>>32) as u32,value,
        0,(1<<20)|1])
}

/// Acquire the released value before issuing the C56F host non-stall IRQ.
/// The interrupt is a hint; callers still acquire the fence and FIFO GET.
pub fn completion(class_engine:u32,address:u64,value:u32)->Result<[u32;15],Error> {
    if value==0{return Err(Error::Address);}
    let released=release(class_engine,address,value)?;
    let mut words=[0;15];words[..8].copy_from_slice(&released);
    words[8..].copy_from_slice(&[(1<<29)|(4<<16)|(0x10>>2),
        (address>>32) as u32,address as u32,value,1,
        (1<<29)|(1<<16)|(0x20>>2),0]);
    Ok(words)
}

fn u32_at(bytes:&[u8],offset:usize)->u32 {u32::from_le_bytes(bytes[offset..offset+4].try_into().unwrap())}

/// R615 FIFO device table: return the engine descriptor and next page index.
/// This table uses RM_ENGINE_TYPE values; channel allocation and promotion
/// use the separate NV2080_ENGINE_TYPE namespace.
pub fn engine_descriptor(bytes:&[u8],base:u32,engine:u32)->Result<(Option<u32>,Option<u32>),Error> {
    if bytes.len()!=3340 || base>=256 || u32_at(bytes,0)!=base || bytes[8]>1 {return Err(Error::Class);}
    let count=u32_at(bytes,4);
    if count>32 || base+count>256 || (bytes[8]!=0 && (count==0 || base+count==256)) {return Err(Error::Class);}
    let mut descriptor=None;
    for i in 0..count as usize {
        let offset=12+i*104;
        if u32_at(bytes,offset+8)==engine {
            if descriptor.is_some() {return Err(Error::Class);}
            descriptor=Some(u32_at(bytes,offset));
        }
    }
    Ok((descriptor,if bytes[8]!=0 {Some(base+count)} else {None}))
}

/// Firmware-sized Falcon context. The native owner currently uses VRAM, so
/// reject a firmware requirement that explicitly restricts storage to sysmem.
pub fn context_bytes(bytes:&[u8],descriptor:u32)->Result<u64,Error> {
    if bytes.len()!=1284 || u32_at(bytes,0)>64 {return Err(Error::Class);}
    let mut size=None;
    for i in 0..u32_at(bytes,0) as usize {
        let offset=4+i*20;
        if u32_at(bytes,offset)!=descriptor {continue;}
        let value=u32_at(bytes,offset+8);
        if size.is_some() || value==0 || value>16<<20 || !(1..=3).contains(&u32_at(bytes,offset+12)) {return Err(Error::Address);}
        size=Some(u64::from(value));
    }
    size.ok_or(Error::Class)
}

/// Promote owned, zeroed, mapped VRAM as the NVDEC Falcon context. No context
/// address or size is inferred from the card model. The owner retains it until
/// the channel and firmware references have been revoked.
pub fn promote(client:u32,channel:u32,instance:u8,virtual_address:u64,bytes:u64)->Result<[u8;560],Error> {
    if client==0 || channel==0 || instance>=8 {return Err(Error::Class);}
    if bytes==0 || bytes>16<<20 || virtual_address==0 || virtual_address&4095!=0
        || virtual_address.checked_add(bytes).is_none_or(|end|end>1<<40) {return Err(Error::Address);}
    let mut out=[0u8;560];
    for (offset,value) in [(0,0x13+u32::from(instance)),(4,client),(12,client),(16,channel)] {
        out[offset..offset+4].copy_from_slice(&value.to_le_bytes());
    }
    for (offset,value) in [(24,virtual_address),(32,bytes)] {
        out[offset..offset+8].copy_from_slice(&value.to_le_bytes());
    }
    Ok(out)
}
