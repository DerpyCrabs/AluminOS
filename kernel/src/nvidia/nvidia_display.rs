//! Numeric display capabilities from NVIDIA's MIT R615 ctrl0073 wire structs.
//! These records grant no register, connector, routing or memory ownership.
#![forbid(unsafe_code)]
extern crate alloc;
#[path="nvidia_dp.rs"]
pub mod dp;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Error {Length,Identity,Signal,Clock,Resources,PresentationStatus{mode:PresentMode,word:u32}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Signal {Tmds,DisplayPort}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct OutputCaps {
    pub display:u32,
    pub signal:Signal,
    pub resource_type:u32,
    pub resource_index:u32,
    pub protocol:u32,
    pub dcb_index:u32,
    pub pixel_clock_limit_hz:u32,
    pub dongle_flags:u32,
    pub dongle_clock_hz:u32,
}
fn word(bytes:&[u8],offset:usize)->u32 {u32::from_le_bytes(bytes[offset..offset+4].try_into().unwrap())}
fn identity(bytes:&[u8],len:usize,id:u32)->Result<(),Error> {
    if bytes.len()!=len {return Err(Error::Length);}
    if id.count_ones()!=1 || word(bytes,0)!=0 || word(bytes,4)!=id {return Err(Error::Identity);}
    Ok(())
}
impl OutputCaps {
    pub fn decode(id:u32,dfp:&[u8],clock:&[u8],resource:&[u8],dongle:Option<&[u8]>)->Result<Self,Error> {
        identity(dfp,16,id)?;identity(clock,20,id)?;identity(resource,56,id)?;
        let signal=match word(dfp,8)&7 {0=>Signal::Tmds,3=>Signal::DisplayPort,_=>return Err(Error::Signal)};
        // This machine has no SLI video bridge: use OR limit, not the combined field.
        let mut limit=word(clock,12).checked_mul(1000).filter(|v|*v!=0).ok_or(Error::Clock)?;
        let mut dongle_flags=0;let mut dongle_clock_hz=0;
        if signal==Signal::Tmds {
            let d=dongle.ok_or(Error::Length)?;identity(d,16,id)?;
            dongle_flags=word(d,8);dongle_clock_hz=word(d,12);
            if dongle_flags&2!=0 {
                let kind=(dongle_flags>>4)&15;
                let adapter_limit=match (kind,dongle_flags&0x100!=0) {
                    (0,_)|(1,false)=>165_000_000, // DP dual-mode type 1 / DVI specification
                    (1,true)=>dongle_clock_hz,
                    _=>return Err(Error::Signal),
                };
                if adapter_limit==0 {return Err(Error::Clock);}
                limit=limit.min(adapter_limit);
            }
        } else if dongle.is_some() {return Err(Error::Signal);}
        Ok(Self {display:id,signal,resource_index:word(resource,8),resource_type:word(resource,12),
            protocol:word(resource,16),dcb_index:word(resource,36),pixel_clock_limit_hz:limit,
            dongle_flags,dongle_clock_hz})
    }
}

/// Native AUX read transaction (R615 NV0073_CTRL_CMD_DP_AUXCH_CTRL).
/// A request length is zero-based on the wire; a response length is not.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct AuxRead {display:u32,address:u32,length:u32}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum AuxReply<'a> {Data(&'a [u8]),Defer {retry_ms:u32},Nack,Timeout}
impl AuxRead {
    pub fn new(display:u32,address:u32,length:u32)->Result<Self,Error> {
        if display.count_ones()!=1 {return Err(Error::Identity);}
        if !(1..=16).contains(&length) || address.checked_add(length).filter(|end|*end<=0x100000).is_none() {
            return Err(Error::Length);
        }
        Ok(Self {display,address,length})
    }
    pub fn parameters(self)->[u8;48] {
        let mut p=[0u8;48];
        for (offset,value) in [(4,self.display),(12,9),(16,self.address),(36,self.length-1)] {
            p[offset..offset+4].copy_from_slice(&value.to_le_bytes());
        }
        p
    }
    pub fn reply(self,p:&[u8])->Result<AuxReply<'_>,Error> {
        identity(p,48,self.display)?;
        if p[8]!=0 || word(p,12)!=9 || word(p,16)!=self.address {return Err(Error::Identity);}
        match word(p,40) {
            0=>{
                let n=word(p,36);
                if n==0 || n>self.length {return Err(Error::Length);}
                Ok(AuxReply::Data(&p[20..20+n as usize]))
            },
            1=>Ok(AuxReply::Nack),
            2=>Ok(AuxReply::Defer {retry_ms:word(p,44)}),
            3=>Ok(AuxReply::Timeout),
            _=>Err(Error::Signal),
        }
    }
}

/// A legacy 8b/10b SST link, constrained by receiver and source capabilities.
/// Decoding capabilities does not mean the link has been trained.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct DpLink {pub rate:u8,pub lanes:u8,pub enhanced:bool}
impl DpLink {
    pub fn receiver(dpcd:&[u8],source_rate:u8)->Result<Self,Error> {
        if dpcd.len()!=16 {return Err(Error::Length);}
        if !(0x10..=0x14).contains(&dpcd[0]) || ![6,10,20,30].contains(&dpcd[1])
            || ![6,10,20,30].contains(&source_rate) || ![1,2,4].contains(&(dpcd[2]&31)) {return Err(Error::Signal);}
        Ok(Self {rate:dpcd[1].min(source_rate),lanes:dpcd[2]&31,enhanced:dpcd[2]&128!=0})
    }
    /// DP_CTRL's err word also contains informational CR/EQ lane counts.
    /// Only those defined count fields may be nonzero on successful training.
    pub fn training_status(status:u32)->bool {
        status&!0xff00==0 && [0,1,2,4,8].contains(&((status>>8)&15))
            && [0,1,2,4,8].contains(&((status>>12)&15))
    }
    pub fn payload_bits_per_second(self)->u64 {u64::from(self.rate)*216_000_000*u64::from(self.lanes)}
    /// Normal single-stream link training; no fake/skip/check-disable flags.
    pub fn training(self,display:u32,enabled:bool)->Result<[u8;28],Error> {
        if display.count_ones()!=1 {return Err(Error::Identity);}
        if ![6,10,20,30].contains(&self.rate) || ![1,2,4].contains(&self.lanes) {return Err(Error::Signal);}
        let mut p=[0;28];
        let cmd=3|if self.enhanced {128} else {0};
        // Zero lanes powers down the link; bandwidth must remain a legal code.
        let data=(u32::from(self.rate)<<8)|if enabled {u32::from(self.lanes)} else {0};
        for (at,value) in [(4,display),(8,cmd),(12,data)] {p[at..at+4].copy_from_slice(&value.to_le_bytes());}
        Ok(p)
    }
    /// Independent DPCD lane status and inter-lane alignment readback.
    pub fn trained(self,status:&[u8])->Result<bool,Error> {
        if status.len()!=6 {return Err(Error::Length);}
        if ![1,2,4].contains(&self.lanes) {return Err(Error::Signal);}
        Ok(status[2]&1!=0 && (0..self.lanes as usize).all(|lane|(status[lane/2]>>((lane%2)*4))&7==7))
    }
}

/// Explicit per-output boot mode policy; IDs are discovered connector masks.
/// Format: hexadecimal-mask:widthxheight@refresh-millihz, separated by commas.
/// Explicit standard override: hexadecimal-mask:ctaVIC; never an automatic fallback.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct ModeRequest {pub display:u32,pub width:u32,pub height:u32,pub refresh:u32,pub cta:Option<u8>}
pub fn mode_requests(text:&str)->Result<alloc::vec::Vec<ModeRequest>,Error> {
    if text.len()>1024 {return Err(Error::Length);}
    let mut result=alloc::vec::Vec::new();
    if text.is_empty() {return Ok(result);}
    for item in text.split(',') {
        let (id,mode)=item.split_once(':').ok_or(Error::Resources)?;
        let display=u32::from_str_radix(id.strip_prefix("0x").unwrap_or(id),16).map_err(|_|Error::Identity)?;
        let request=if let Some(code)=mode.strip_prefix("cta") {
            let vic:u8=code.parse().map_err(|_|Error::Resources)?;
            if vic==0 || vic>127 {return Err(Error::Resources);}
            let t=aluminos_display::edid::cta_timing(vic).ok_or(Error::Resources)?;
            ModeRequest {display,width:t.width,height:t.height,refresh:t.refresh_millihz().ok_or(Error::Resources)?,cta:Some(vic)}
        } else {
            let (size,hz)=mode.split_once('@').ok_or(Error::Resources)?;
            let (width,height)=size.split_once('x').ok_or(Error::Resources)?;
            ModeRequest {display,width:width.parse().map_err(|_|Error::Resources)?,height:height.parse().map_err(|_|Error::Resources)?,refresh:hz.parse().map_err(|_|Error::Resources)?,cta:None}
        };
        if display.count_ones()!=1 || result.iter().any(|r:&ModeRequest|r.display==display) {return Err(Error::Identity);}
        if request.width==0 || request.height==0 || request.width>8192 || request.height>8192 || request.refresh==0 {return Err(Error::Resources);}
        result.push(request);
    }
    Ok(result)
}

/// Physical heads from SYSTEM_GET_NUM_HEADS, with CLIENT filtering disabled.
/// The C67D SOR owner mask represents eight heads; reject wider configurations.
pub fn head_count(parameters:&[u8])->Result<u32,Error> {
    if parameters.len()!=12 {return Err(Error::Length);}
    if word(parameters,0)!=0 || word(parameters,4)!=0 {return Err(Error::Identity);}
    let count=word(parameters,8);
    if !(1..=8).contains(&count) {return Err(Error::Resources);}
    Ok(count)
}

/// Assign an unused transmitter through RM's crossbar, never by connector index.
/// Exclusions reserve earlier assignments until their heads become active.
pub fn assign_sor(display:u32,excluded:u8)->Result<[u8;80],Error> {
    if display.count_ones()!=1 || excluded&!15!=0 {return Err(Error::Identity);}
    let mut p=[0;80];p[4..8].copy_from_slice(&display.to_le_bytes());p[8]=excluded;
    Ok(p)
}
/// A single-stream assignment must identify exactly one non-excluded SOR in
/// both the legacy map and the tagged map. A numeric SOR is not ownership alone.
pub fn assigned_sor(p:&[u8],display:u32,excluded:u8)->Result<u32,Error> {
    if p.len()!=80 {return Err(Error::Length);}
    if display.count_ones()!=1 || word(p,0)!=0 || word(p,4)!=display || p[8]!=excluded
        || word(p,12)!=0 || word(p,16)!=0 || p[20]!=0 || excluded&!15!=0 {return Err(Error::Identity);}
    let mut selected=None;
    for i in 0..4 {
        let legacy=word(p,24+i*4);let mask=word(p,40+i*8);let kind=word(p,44+i*8);
        if legacy!=mask {return Err(Error::Resources);}
        if mask&display!=0 {
            if kind!=1 || excluded&(1<<i)!=0 || selected.is_some() {return Err(Error::Resources);}
            selected=Some(i as u32);
        }
    }
    selected.ok_or(Error::Resources)
}

/// A 4 KiB coherent RAM pushbuffer, with an exact extent and no global hash entry.
pub fn push_context(memory:u32)->Result<[u8;32],Error> {
    if memory==0 {return Err(Error::Identity);}
    let mut p=[0;32];p[4..8].copy_from_slice(&(1u32<<29).to_le_bytes());
    p[8..12].copy_from_slice(&memory.to_le_bytes());p[24..32].copy_from_slice(&4095u64.to_le_bytes());Ok(p)
}
pub fn core_channel(context:u32)->Result<[u8;40],Error> {
    if context==0 {return Err(Error::Identity);}
    let mut p=[0;40];p[4..8].copy_from_slice(&context.to_le_bytes());Ok(p)
}
/// Firmware's physical display-channel descriptor, separate from RM handles.
/// Single-subdevice C67D, contiguous 4 KiB coherent system-memory pushbuffer.
pub fn core_pushbuffer(address:u64)->Result<[u8;56],Error> {
    if address==0 || address&4095!=0 || address.checked_add(4096).is_none_or(|end|end>1<<40) {return Err(Error::Resources);}
    let mut p=[0;56];p[..4].copy_from_slice(&1u32.to_le_bytes());
    p[8..16].copy_from_slice(&address.to_le_bytes());p[16..24].copy_from_slice(&4095u64.to_le_bytes());
    p[24..28].copy_from_slice(&1u32.to_le_bytes());p[28..32].copy_from_slice(&0xc67du32.to_le_bytes());
    p[36]=1;p[40..44].copy_from_slice(&3u32.to_le_bytes());Ok(p)
}

/// Select our sole GPU and two protocol NOPs; no modeset side effects.
pub const CORE_PROBE:[u32;3]=[0x60000001,0,0];
#[derive(Debug,PartialEq,Eq)]
pub enum DrainError<E> {Read(E),Clock,Timeout,Pointer}
pub fn drain<E>(read:impl FnMut()->Result<u32,E>,now:impl FnMut()->u64,
    target:u32,timeout:u64,budget:u32)->Result<(),DrainError<E>> {
    drain_pointer(read,now,target,timeout,budget,false)
}
/// Ring GET may still be in the old tail while PUT has wrapped to the head.
/// Equality proves consumption; numerical ordering is not meaningful here.
pub fn drain_ring<E>(read:impl FnMut()->Result<u32,E>,now:impl FnMut()->u64,
    target:u32,timeout:u64,budget:u32)->Result<(),DrainError<E>> {
    drain_pointer(read,now,target,timeout,budget,true)
}
fn drain_pointer<E>(mut read:impl FnMut()->Result<u32,E>,mut now:impl FnMut()->u64,
    target:u32,timeout:u64,budget:u32,ring:bool)->Result<(),DrainError<E>> {
    if (!ring && target==0) || target>=4096 || target&3!=0 {return Err(DrainError::Pointer);}
    let start=now();let mut previous=start;
    for _ in 0..budget {
        let get=read().map_err(DrainError::Read)?;
        if get&3!=0 || get>=4096 || (!ring && get>target) {return Err(DrainError::Pointer);}
        if get==target {return Ok(());}
        let time=now();if time<previous {return Err(DrainError::Clock);}previous=time;
        if time-start>=timeout {return Err(DrainError::Timeout);}
        core::hint::spin_loop();
    }
    Err(DrainError::Timeout)
}

/// One core UPDATE, no head/window interlocks yet. Offset is a 16-byte
/// completion slot in the separately owned notifier page.
pub fn core_update(notifier:u32,offset:u32)->Result<[u32;11],Error> {
    if notifier==0 {return Err(Error::Identity);}
    if offset&15!=0 || offset>4096-16 {return Err(Error::Resources);}
    Ok([0x60000001,0x40208,notifier,0x4020c,0x1000|offset,
        0x40218,0,0x4021c,0,0x40200,1])
}
/// Convert the hardware notifier state to the bounded completion wait domain.
pub fn completion_progress(word:u32)->Result<u32,Error> {
    match word>>30 {0|1=>Ok(0),2=>Ok(4),_=>Err(Error::Resources)}
}

/// NVIDIA nvkms-sync.c guarantees the hardware never writes low timestamp 1.
/// TIME_1_NSEC is 28:0: NVIDIA published ampere/ga100/dev_vm.h
/// NV_VIRTUAL_FUNCTION_TIME_1_NSEC and volta/gv100/dev_usermode.h
/// NV_USERMODE_TIME_1_NSEC. Thus
/// 0xffffffff is outside the 61-bit GPU nanosecond timer's high-word domain.
/// Unlike the upstream practical high=0 sentinel, this works during early boot.
pub const WINDOW_NOTIFIER_PENDING:[u32;4]=[0,0,1,u32::MAX];
/// Status may precede the two independent 4-byte timestamp writes. Call only
/// after BEGUN/FINISHED, and only for a slot armed with WINDOW_NOTIFIER_PENDING.
/// Both limbs must replace their sentinels; re-reading rejects torn snapshots.
pub fn window_timestamp<E>(mut read:impl FnMut(usize)->Result<u32,E>)->Result<Option<u64>,E> {
    let low=read(8)?;let high=read(12)?;
    if low==WINDOW_NOTIFIER_PENDING[2] || high>0x1fffffff {return Ok(None);}
    if low!=read(8)? || high!=read(12)? {return Ok(None);}
    Ok(Some(u64::from(low)|(u64::from(high)<<32)))
}

/// Status and timestamp are separately published. Only a newer stamp may
/// retire this flip; the caller owns the deadline for an unchanged slot.
pub fn next_window_timestamp<E>(previous:u64, read:impl FnMut(usize)->Result<u32,E>)->Result<Option<u64>,E> {
    Ok(window_timestamp(read)?.filter(|stamp| *stamp > previous))
}

pub const INSTANCE_BYTES:usize=65536;
#[derive(Clone,Copy,Debug)]
pub struct Binding {pub client:u32,pub handle:u32,pub channel:u8,pub address:u64,pub bytes:usize,pub memory:Memory,pub layout:Layout}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Memory {CoherentRam,VideoRam}
/// C67D context-DMA layout, independent of its physical memory target.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Layout {Pitch,BlockLinear}
/// A previously unused object and hash slot. Publish object words before hash
/// words; do not submit commands using the new handle until both are visible.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct InstanceEntry {pub object_offset:usize,pub object:[u32;8],pub hash_offset:usize,pub hash:[u32;2]}
impl InstanceEntry {
    pub fn apply(self,out:&mut [u8])->Result<(),Error> {
        if out.len()!=INSTANCE_BYTES {return Err(Error::Length);}
        for (base,words) in [(self.object_offset,self.object.as_slice()),(self.hash_offset,self.hash.as_slice())] {
            if base.checked_add(words.len()*4).is_none_or(|end|end>out.len()) {return Err(Error::Resources);}
            for (i,value) in words.iter().enumerate() {out[base+i*4..base+i*4+4].copy_from_slice(&value.to_le_bytes());}
        }
        Ok(())
    }
}
/// Plan an insertion without touching any live entry. The owner serializes
/// planning and publication and retains the backing through display retirement.
pub fn instance_entry(table:&[u8],b:Binding)->Result<InstanceEntry,Error> {
    if table.len()!=INSTANCE_BYTES {return Err(Error::Length);}
    if b.handle==0 || b.channel>=128 || b.address==0 || b.address&4095!=0 || b.bytes==0 || b.bytes%4096!=0
        || b.address.checked_add(b.bytes as u64).is_none_or(|end|end>1<<40) {return Err(Error::Resources);}
    for i in 0..1024 {
        let data=word(table,i*8+4);
        if word(table,i*8)==b.handle && data&0x3fff==b.client&0x3fff && data>>25==u32::from(b.channel) {
            return Err(Error::Identity);
        }
    }
    let hash=((b.handle&1023)^((b.handle>>10)&1023)^((b.handle>>20)&1023)
        ^((b.client&255)<<2 | b.handle>>30)^((u32::from(b.channel)&15)<<6 | (b.client>>8)&63)
        ^(u32::from(b.channel)>>4)) as usize;
    let slot=(0..1024).map(|j|(hash+j)&1023).find(|j|word(table,j*8)==0).ok_or(Error::Resources)?;
    let offset=(0x2000..INSTANCE_BYTES).step_by(32).find(|&o|table[o..o+32].iter().all(|&v|v==0)).ok_or(Error::Resources)?;
    let limit=b.address+b.bytes as u64-1;
    let flags=(match b.memory {Memory::CoherentRam=>7,Memory::VideoRam=>5}) | if b.layout==Layout::BlockLinear {1<<20} else {0};
    Ok(InstanceEntry {object_offset:offset,object:[flags,(b.address>>8) as u32,(b.address>>40) as u32,
        (limit>>8) as u32,(limit>>40) as u32,0,0,0],hash_offset:slot*8,
        hash:[b.handle,(b.client&0x3fff)|(((offset>>5) as u32)<<14)|(u32::from(b.channel)<<25)]})
}
/// Build the C67D hardware hash/object table before publishing its owned RAM.
/// Values are hardware descriptors, independent of the RM object's namespace.
pub fn instance_table(out:&mut [u8],bindings:&[Binding])->Result<(),Error> {
    if out.len()!=INSTANCE_BYTES || bindings.len()>1024 {return Err(Error::Length);}
    out.fill(0);
    for &binding in bindings {instance_entry(out,binding)?.apply(out)?;}
    Ok(())
}
pub fn instance_memory(address:u64)->Result<[u8;24],Error> {
    if address==0 || address&65535!=0 || address.checked_add(INSTANCE_BYTES as u64).is_none_or(|end|end>1<<40) {return Err(Error::Resources);}
    let mut p=[0;24];p[..8].copy_from_slice(&address.to_le_bytes());
    p[8..16].copy_from_slice(&(INSTANCE_BYTES as u64).to_le_bytes());
    p[16..20].copy_from_slice(&1u32.to_le_bytes());p[20..24].copy_from_slice(&1u32.to_le_bytes());Ok(p)
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Raster {pub timing:aluminos_display::edid::Timing,pub size:u32,pub sync_end:u32,pub blank_end:u32,pub blank_start:u32,pub idle:u32}
impl Raster {
    pub fn checked(t:aluminos_display::edid::Timing,clock_limit:u32)->Result<Self,Error> {
        if t.pixel_clock_hz==0 || t.pixel_clock_hz>clock_limit || t.pixel_clock_hz>0x7fffffff
            || t.width==0 || t.height==0 || t.width>8192 || t.height>8192
            || t.width>=t.hsync_start || t.hsync_start>=t.hsync_end || t.hsync_end>=t.htotal || t.htotal>32767
            || t.height>=t.vsync_start || t.vsync_start>=t.vsync_end || t.vsync_end>=t.vtotal || t.vtotal>32767 {
            return Err(Error::Resources);
        }
        let pack=|x:u32,y:u32|x|(y<<16);
        let hb=t.htotal-t.hsync_start;let vb=t.vtotal-t.vsync_start;
        if vb<2 {return Err(Error::Resources);}
        Ok(Self {timing:t,size:pack(t.htotal,t.vtotal),
            sync_end:pack(t.hsync_end-t.hsync_start-1,t.vsync_end-t.vsync_start-1),
            blank_end:pack(hb-1,vb-1),blank_start:pack(t.width+hb-1,t.height+vb-1),
            idle:pack(vb,t.vsync_start-t.height)})
    }
    /// Conservative RGB 8-bit TMDS policy. DP needs bandwidth/link training
    /// validation before it can enter this mode-setting path.
    pub fn select(edid:&aluminos_display::edid::Edid,caps:&OutputCaps)->Result<Self,Error> {
        if !edid.digital || caps.signal!=Signal::Tmds || caps.resource_type!=2 || ![1,2,5].contains(&caps.protocol) {return Err(Error::Signal);}
        if let Some(t)=edid.preferred.filter(|t|edid.detailed.contains(t)) {
            if let Ok(r)=Self::checked(t,caps.pixel_clock_limit_hz) {return Ok(r);}
        }
        edid.detailed.iter().chain(&edid.cta).filter_map(|t|Self::checked(*t,caps.pixel_clock_limit_hz).ok())
            .max_by_key(|r|(u64::from(r.timing.width)*u64::from(r.timing.height),r.timing.refresh_millihz().unwrap_or(0)))
            .ok_or(Error::Resources)
    }
    /// Select only an advertised mode matching a user's explicit request.
    /// 0.5 Hz tolerance accommodates nominal 60/120 Hz EDID clock rounding.
    /// DP bandwidth is a preliminary bound; training and transport IMP are
    /// required separately before committing a DisplayPort mode.
    pub fn requested(edid:&aluminos_display::edid::Edid,caps:&OutputCaps,link:Option<DpLink>,
        width:u32,height:u32,refresh_millihz:u32)->Result<Self,Error> {
        if !edid.digital || caps.resource_type!=2 || width==0 || height==0 || refresh_millihz==0 {return Err(Error::Resources);}
        match (caps.signal,link) {
            (Signal::Tmds,None) if [1,2,5].contains(&caps.protocol)=>{},
            (Signal::DisplayPort,Some(l)) if [8,9].contains(&caps.protocol)=>{l.training(caps.display,true)?;},
            _=>return Err(Error::Signal),
        }
        edid.detailed.iter().chain(&edid.cta).filter(|t|t.width==width && t.height==height)
            .filter_map(|t|Self::checked(*t,caps.pixel_clock_limit_hz).ok())
            .filter(|r|link.is_none_or(|l|u64::from(r.timing.pixel_clock_hz)*24<l.payload_bits_per_second()))
            .filter_map(|r|r.timing.refresh_millihz().map(|hz|(hz.abs_diff(refresh_millihz),r)))
            .filter(|(delta,_)|*delta<=500).min_by_key(|(delta,_)|*delta).map(|(_,r)|r).ok_or(Error::Resources)
    }
    /// Explicit operator-selected CTA timing, even if absent from EDID.
    /// This never participates in automatic selection; transport limits and IMP still apply.
    pub fn explicit_cta(edid:&aluminos_display::edid::Edid,caps:&OutputCaps,link:Option<DpLink>,vic:u8)->Result<Self,Error> {
        if !edid.digital || caps.resource_type!=2 || vic==0 || vic>127 {return Err(Error::Resources);}
        match (caps.signal,link) {
            (Signal::Tmds,None) if [1,2,5].contains(&caps.protocol)=>{},
            (Signal::DisplayPort,Some(l)) if [8,9].contains(&caps.protocol)=>{l.training(caps.display,true)?;},
            _=>return Err(Error::Signal),
        }
        let timing=aluminos_display::edid::cta_timing(vic).ok_or(Error::Resources)?;
        let raster=Self::checked(timing,caps.pixel_clock_limit_hz)?;
        if link.is_some_and(|l|u64::from(timing.pixel_clock_hz)*24>=l.payload_bits_per_second()) {return Err(Error::Clock);}
        Ok(raster)
    }
    /// Methods for the selected head, excluding activation, routing and UPDATE.
    pub fn methods(self,head:u32)->Result<[(u32,u32);10],Error> {
        if head>=8 {return Err(Error::Resources);}
        let base=head*0x400;
        Ok([(0x2064+base,self.size),(0x2068+base,self.sync_end),(0x206c+base,self.blank_end),
            (0x2070+base,self.blank_start),(0x2218+base,self.idle),
            (0x200c+base,self.timing.pixel_clock_hz),(0x201c+base,0),(0x2028+base,self.timing.pixel_clock_hz),
            (0x22d0+base,0),(0x2364+base,0)])
    }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Surface {pub width:u32,pub height:u32,pub pitch:u32,pub bytes:usize}
impl Surface {
    pub fn new(width:u32,height:u32)->Result<Self,Error> {
        if width==0 || height==0 || width>8192 || height>8192 {return Err(Error::Resources);}
        let pitch=(width*4+63)&!63;
        if pitch/64>8191 {return Err(Error::Resources);}
        let bytes=((u64::from(pitch)*u64::from(height)+4095)&!4095) as usize;
        Ok(Self {width,height,pitch,bytes})
    }
    #[cfg(test)]
    pub fn paint(self,out:&mut [u8])->Result<(),Error> {self.paint_frame(out,false)}
    pub fn paint_frame(self,out:&mut [u8],alternate:bool)->Result<(),Error> {
        if out.len()!=self.bytes {return Err(Error::Length);}
        out.fill(0);
        for y in 0..self.height {for x in 0..self.width {
            let color:u32=if x==0 || y==0 || x+1==self.width || y+1==self.height {0xffffffff}
                else {match ((x>=self.width/2)^alternate,y>=self.height/2) {(false,false)=>0xffd84040,(true,false)=>0xff40c060,(false,true)=>0xff4070d8,(true,true)=>0xffe0c040}};
            let at=(y*self.pitch+x*4) as usize;out[at..at+4].copy_from_slice(&color.to_le_bytes());
        }}
        Ok(())
    }
    pub fn methods(self,context:u32)->Result<[(u32,u32);7],Error> {
        if context==0 {return Err(Error::Identity);}
        Ok([(0x224,self.width|(self.height<<16)),(0x228,0),(0x230,self.pitch/64),
            (0x22c,0xcf),(0x240,context),(0x260,0),(0x308,0)])
    }
}
/// Uncompressed, single-sample BGRA8 TuringColor2D layout supplied by NIL.
/// This validates numeric geometry only; it grants no allocation or scanout lease.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct BlockLinearSurface {width:u32,height:u32,row_bytes:u32,block_height:u8,bytes:u64}
impl BlockLinearSurface {
    pub fn new(width:u32,height:u32,row_bytes:u32,block_height:u8,bytes:u64)->Result<Self,Error> {
        if width==0 || height==0 || width>8192 || height>8192 || block_height>5
            || row_bytes<width*4 || row_bytes&63!=0 || row_bytes/64>8191 {
            return Err(Error::Resources);
        }
        // TuringColor2D GOBs are 64 bytes by 8 rows, with no X/Z blocks.
        let rows=8u64<<block_height;
        let padded_rows=(u64::from(height)+rows-1)&!(rows-1);
        let alignment=4096u64.max(512u64<<block_height);
        let minimum=(u64::from(row_bytes)*padded_rows+alignment-1)&!(alignment-1);
        if bytes<minimum || bytes%alignment!=0 {return Err(Error::Resources);}
        Ok(Self {width,height,row_bytes,block_height,bytes})
    }
    #[cfg(test)]
    pub fn bytes(self)->u64 {self.bytes}
    pub fn methods(self,context:u32)->Result<[(u32,u32);7],Error> {
        if context==0 {return Err(Error::Identity);}
        // C67E has no SET_STORAGE layout bit: the context DMA selects it.
        // Pitch is a count of 64-byte-wide blocks, not bytes per block row.
        Ok([(0x224,self.width|(self.height<<16)),(0x228,u32::from(self.block_height)),
            (0x230,self.row_bytes/64),(0x22c,0xcf),(0x240,context),(0x260,0),(0x308,0)])
    }
}

pub fn window_channel(context:u32,window:u32)->Result<[u8;40],Error> {
    if window>=32 {return Err(Error::Resources);}
    let mut p=core_channel(context)?;p[..4].copy_from_slice(&window.to_le_bytes());Ok(p)
}
pub fn window_pushbuffer(address:u64,window:u32)->Result<[u8;56],Error> {
    if window>=32 {return Err(Error::Resources);}
    let mut p=core_pushbuffer(address)?;p[28..32].copy_from_slice(&0xc67eu32.to_le_bytes());
    p[32..36].copy_from_slice(&window.to_le_bytes());Ok(p)
}

#[derive(Clone,Copy,Debug)]
pub struct ModeUse {pub head:u32,pub window:u32,pub raster:Raster}
/// R615 IMP request for 1:1 RGB scanout, without cursor, LUTs, DSC or rotation.
/// Arrays are packed by count; head/window indices remain hardware identities.
pub fn mode_possible(modes:&[ModeUse])->Result<[u8;2048],Error> {
    if modes.len()>8 {return Err(Error::Resources);}
    let mut p=[0;2048];p[4]=modes.len() as u8;p[5]=modes.len() as u8;
    let set=|p:&mut [u8],at:usize,value:u32|p[at..at+4].copy_from_slice(&value.to_le_bytes());
    let mut heads=0u32;let mut windows=0u32;
    for (i,m) in modes.iter().enumerate() {
        if m.head>=8 || m.window>=32 || heads&(1<<m.head)!=0 || windows&(1<<m.window)!=0 {return Err(Error::Resources);}
        heads|=1<<m.head;windows|=1<<m.window;
        if Raster::checked(m.raster.timing,u32::MAX)?!=m.raster || m.raster.timing.pixel_clock_hz%1000!=0 {return Err(Error::Resources);}
        let h=8+i*92;let r=m.raster;p[h]=m.head as u8;
        for (o,v) in [(4,r.timing.pixel_clock_hz/1000),(8,r.size&65535),(12,r.size>>16),
            (16,r.blank_start&65535),(20,r.blank_start>>16),(24,r.blank_end&65535),(28,r.blank_end>>16),
            (44,0x10),(52,0x10),(56,1024),(60,1024),(68,r.idle)] {set(&mut p,h+o,v);}
        p[h+64]=2;
        let w=744+i*36;
        for (o,v) in [(0,m.window),(4,m.head),(8,4),(16,r.timing.width),(20,1024),(24,1024)] {set(&mut p,w+o,v);}
        p[w+28]=2;p[w+33]=1; // two vertical taps, pitch-only surface
    }
    set(&mut p,1896,2); // request the minimum required dGPU performance state
    Ok(p)
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct ModePerformance {pub virtual_state:u32,pub pstate:u32}
pub fn mode_possible_result(p:&[u8],request:&[u8;2048])->Result<ModePerformance,Error> {
    if p.len()!=2048 {return Err(Error::Length);}
    if p[..1904]!=request[..1904] {return Err(Error::Identity);}
    if p[1904]!=1 {return Err(Error::Resources);}
    // Zero is a valid v-state/P0. Bandwidth and hub-clock outputs are
    // Tegra-only and must not gate a discrete GPU mode.
    Ok(ModePerformance {virtual_state:word(p,1916),pstate:word(p,1920)})
}

impl Raster {
    /// Full-size RGB head path, with no locks, cursor, output LUT or CSC.
    /// This is the documented integer color-passthrough path for direct scanout.
    pub fn primary_head(self,head:u32,display:u32)->Result<[(u32,u32);17],Error> {
        if head>=8 || display.count_ones()!=1 {return Err(Error::Identity);}
        if Self::checked(self.timing,u32::MAX)?!=self {return Err(Error::Resources);}
        let size=self.timing.width|(self.timing.height<<16);
        let output=1|(u32::from(!self.timing.hsync_positive)<<2)
            |(u32::from(!self.timing.vsync_positive)<<3)|(4<<4)|(0x3f<<26);
        let mut methods=[(0x2000,0),(0x2004,output),(0x2008,0),(0x2014,0x11),
            (0x2020,display),(0x2024,0),(0x2048,0),(0x204c,size),(0x2058,size),
            (0x205c,0),(0x209c,0xcf),(0x2240,0),(0x2288,0),(0x229c,0),
            (0x2030,1<<12),(0x2034,0),(0x202c,1024|(1024<<16))];
        for (m,_) in &mut methods {*m+=head*0x400;}
        Ok(methods)
    }
    pub fn primary_usage(self,window:u32)->Result<[(u32,u32);3],Error> {
        if window>=32 || Self::checked(self.timing,u32::MAX)?!=self {return Err(Error::Resources);}
        Ok([(0x1004+window*0x80,4),(0x100c+window*0x80,1024|(1024<<16)),
            (0x1010+window*0x80,self.timing.width|(1<<20))])
    }
}
impl Surface {
    /// Unscaled integer RGB with identity FMT, no pre-composition LUT/CSC,
    /// and the hardware's direct composition bypass. One surface per head.
    pub fn primary_window(self)->Result<[(u32,u32);27],Error> {
        if Self::new(self.width,self.height)?!=self {return Err(Error::Resources);}
        let size=self.width|(self.height<<16);
        let mut methods=[(0x290,0),(0x294,0),(0x298,size),(0x2a4,size),
            (0x2a8,0x11),(0x2ec,1<<16),(0x33c,0),(0x444,0),(0x528,0),
            (0x45c,0),(0x4a0,0),(0x4bc,0),(0x53c,0),(0x580,0),(0x59c,0),
            (0,0),(0,0),(0,0),(0,0),(0,0),(0,0),(0,0),(0,0),(0,0),(0,0),(0,0),(0,0)];
        // FMT is a 3x4 signed 5.16 matrix, not an implicit RGB conversion.
        for i in 0..12 {methods[15+i]=(0x400+i as u32*4,if i==0 || i==5 || i==10 {1<<16} else {0});}
        Ok(methods)
    }
}

pub fn routed_output(sor:u32,head:u32,protocol:u32,enabled:bool)->Result<(u32,u32),Error> {
    if sor>=4 || head>=8 || ![1,2,5,8,9].contains(&protocol) {return Err(Error::Resources);}
    Ok((0x300+sor*32,if enabled {(1<<head)|(protocol<<8)} else {0}))
}
pub fn window_update(windows:u32)->[u32;6] {[(1<<18)|0x370,1,(1<<18)|0x374,windows,(1<<18)|0x200,1]}
pub fn interlocked_update(notifier:u32,offset:u32,windows:u32)->Result<[u32;11],Error> {
    let mut words=core_update(notifier,offset)?;words[8]=windows;Ok(words)
}
pub fn hdmi_enable(display:u32,enabled:bool)->Result<[u8;12],Error> {
    if display.count_ones()!=1 {return Err(Error::Identity);}
    let mut p=[0;12];p[4..8].copy_from_slice(&display.to_le_bytes());p[8]=u8::from(enabled);Ok(p)
}

/// NV0073_CTRL_CMD_SPECIFIC_SET_HDMI_AUDIO_MUTESTREAM (MIT R615 ABI).
/// HDMI transport enable and HDA converter enable do not clear source mute.
pub fn hdmi_audio_mute(display:u32,muted:bool)->Result<[u8;12],Error> {
    if display.count_ones()!=1 {return Err(Error::Identity);}
    let mut p=[0;12];p[4..8].copy_from_slice(&display.to_le_bytes());p[8]=u8::from(muted);Ok(p)
}

/// Clear sink AVMUTE with a repeating HDMI General Control Packet. The native
/// scanout uses 8-bit RGB, so default color depth and packing phase are valid.
/// NV0073_CTRL_SPECIFIC_SET_OD_PACKET_PARAMS: byte packet follows NvBool at 20.
pub fn hdmi_clear_avmute(display:u32)->Result<[u8;60],Error> {
    if display.count_ones()!=1 {return Err(Error::Identity);}
    let mut p=[0;60];p[4..8].copy_from_slice(&display.to_le_bytes());
    p[8..12].copy_from_slice(&1u32.to_le_bytes()); // enable, every frame
    p[12..16].copy_from_slice(&10u32.to_le_bytes());
    p[21]=3; // General Control Packet header
    p[24]=0x10; // Clear_AVMUTE
    Ok(p)
}

/// NV0073_CTRL_DFP_SET_ELD_AUDIO_CAP_PARAMS, NVIDIA MIT R615 ctrl0073dfp.h.
/// The RM client supplies the complete 96-byte ELD buffer (including padding).
pub fn eld_audio(display:u32,eld:Option<&[u8]>,rate:u32,entry:u32)->Result<[u8;120],Error>{
    if display.count_ones()!=1{return Err(Error::Identity);}
    let mut p=[0;120];p[4..8].copy_from_slice(&display.to_le_bytes());
    if let Some(eld)=eld {
        if eld.len()<20 || eld.len()>80 || eld.len()%4!=0 || !(1..=7).contains(&rate) || entry>3 {
            return Err(Error::Length);
        }
        p[8..12].copy_from_slice(&96u32.to_le_bytes());
        p[12..12+eld.len()].copy_from_slice(eld);
        p[108..112].copy_from_slice(&rate.to_le_bytes());
        p[112..116].copy_from_slice(&3u32.to_le_bytes());
        p[116..120].copy_from_slice(&entry.to_le_bytes());
    } else {
        if rate!=0 || entry!=7{return Err(Error::Resources);}
        p[116..120].copy_from_slice(&7u32.to_le_bytes());
    }
    Ok(p)
}

/// A poll may first observe either BEGUN or FINISHED (NV_DISP_NOTIFIER__0_STATUS).
/// Reject tearing flips in the native synchronized presentation path.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum PresentMode {Fifo,Immediate}
pub fn presentation_progress(word:u32)->Result<u32,Error> {presentation_progress_mode(word,PresentMode::Fifo)}
pub fn presentation_progress_mode(word:u32,mode:PresentMode)->Result<u32,Error> {
    match word >> 30 {
        0 => Ok(0),
        1 | 2 if mode == PresentMode::Immediate || word & (1 << 9) == 0 => Ok(4),
        _ => Err(Error::PresentationStatus { mode, word }),
    }
}

/// Probe-scoped VRAM arena. Only unreserved ISO-capable regions explicitly
/// delegated by GSP are usable. Allocations remain reserved until GPU teardown;
/// neither unregistering an RM alias nor flipping away makes them reusable.
#[derive(Debug)]
pub struct VramPool {ranges:[(u64,u64,bool);16]}
impl VramPool {
    /// Transfer the unallocated tails to the render allocator. Existing display
    /// extents stay reserved; this bootstrap arena cannot allocate them again.
    pub fn take_remaining(&mut self)->[(u64,u64,bool);16] {core::mem::take(&mut self.ranges)}
    pub fn from_regions(bytes:&[u8],firmware_boundary:u64)->Result<Self,Error> {
        if bytes.len()!=904 {return Err(Error::Length);}
        let count=word(bytes,0) as usize;
        if count==0 || count>16 {return Err(Error::Resources);}
        let mut ranges=[(0,0,false);16];
        for i in 0..count {
            let b=&bytes[8+i*56..8+(i+1)*56];
            let base=u64::from_le_bytes(b[..8].try_into().unwrap());
            let end=u64::from_le_bytes(b[8..16].try_into().unwrap()).checked_add(1).ok_or(Error::Resources)?;
            let reserved=u64::from_le_bytes(b[16..24].try_into().unwrap());
            if base>=end || reserved>end-base || b[28]>1 || b[29]>1 || b[30]>1 {return Err(Error::Resources);}
            if word(b,52)!=0 || reserved!=0 || b[29]!=1 || b[30]!=0 {continue;}
            if end>firmware_boundary || base&65535!=0 || end&65535!=0 {return Err(Error::Resources);}
            if ranges[..i].iter().any(|&(lo,hi,_)|base<hi && lo<end) {return Err(Error::Resources);}
            ranges[i]=(base,end,b[28]==1);
        }
        if ranges.iter().all(|&(lo,hi,_)|lo==hi) {return Err(Error::Resources);}
        Ok(Self {ranges})
    }
    pub fn allocate(&mut self,bytes:u64)->Result<(u64,u64),Error> {
        let size=bytes.checked_add(65535).ok_or(Error::Resources)?&!65535;
        if size==0 {return Err(Error::Resources);}
        for (next,end,_) in &mut self.ranges {
            if *end-*next>=size {let base=*next;*next+=size;return Ok((base,size));}
        }
        Err(Error::Resources)
    }
}

/// Numeric write reservation for a display DMA ring. GET only proves command
/// consumption, never presentation completion or permission to modify scanout.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct PushReservation {pub start:usize,pub put:usize,pub jump:Option<usize>}
pub fn reserve_push(put:usize,get:usize,words:usize,bytes:usize)->Result<Option<PushReservation>,Error> {
    // Keep one word for JUMP and the documented five-word pusher chase gap.
    if !(32..=65536).contains(&bytes) || bytes&3!=0 || put&3!=0 || get&3!=0 || put>bytes-4 || get>bytes-4
        || words==0 || words>(bytes-24)/4 {return Err(Error::Resources);}
    let length=words*4;
    if put<get {
        return Ok((put+length+20<get).then_some(PushReservation {start:put,put:put+length,jump:None}));
    }
    if put+length<=bytes-4 {
        return Ok(Some(PushReservation {start:put,put:put+length,jump:None}));
    }
    Ok((length+20<get).then_some(PushReservation {start:0,put:length,jump:Some(put)}))
}

/// A page flip on an already configured window. No core or other-output
/// interlock: topology/modesetting remains a separate transaction.
/// Consecutive updates must alternate notifier slots; reusing an unchanged
/// address with unchanged scanout state did not emit a second notification on
/// A2000. Reclaim a slot only after its preceding timestamp is published.
pub fn present_window(surface:Surface,context:u32,notifier:u32,offset:u32,window:u32)->Result<[u32;25],Error> {
    present_window_mode(surface,context,notifier,offset,window,PresentMode::Fifo)
}
pub fn present_window_mode(surface:Surface,context:u32,notifier:u32,offset:u32,window:u32,mode:PresentMode)->Result<[u32;25],Error> {
    if Surface::new(surface.width,surface.height)?!=surface || context==0 || notifier==0
        || window>=32 || offset&15!=0 || offset>4096-16 {return Err(Error::Resources);}
    present_surface_methods(surface.methods(context)?,notifier,offset,window,mode)
}
pub fn present_blocklinear_mode(surface:BlockLinearSurface,context:u32,notifier:u32,offset:u32,window:u32,mode:PresentMode)->Result<[u32;25],Error> {
    present_surface_methods(surface.methods(context)?,notifier,offset,window,mode)
}
fn present_surface_methods(methods:[(u32,u32);7],notifier:u32,offset:u32,window:u32,mode:PresentMode)->Result<[u32;25],Error> {
    if notifier==0 || window>=32 || offset&15!=0 || offset>4096-16 {return Err(Error::Resources);}
    let mut words=[0;25];words[0]=0x60000001;
    for (i,(method,value)) in methods.into_iter().enumerate() {
        words[1+i*2]=(1<<18)|method;
        // C37E SET_PRESENT_CONTROL: interval[3:0], begin mode[6:4].
        // Immediate changes the scanout at once; it still requires a real
        // BEGUN notifier before the previous display allocation can be reused.
        words[2+i*2]=if method==0x308 {match mode {PresentMode::Fifo=>1,PresentMode::Immediate=>1<<4}} else {value};
    }
    words[15..].copy_from_slice(&[(1<<18)|0x21c,notifier,(1<<18)|0x220,offset,
        (1<<18)|0x370,0,(1<<18)|0x374,1<<window,(1<<18)|0x200,1]);
    Ok(words)
}

/// Same non-tearing window update, requesting a channel-awaken interrupt.
/// The caller must own and service the display interrupt source before use.
#[cfg(test)]
pub fn present_window_awaken(surface:Surface,context:u32,notifier:u32,offset:u32,window:u32)->Result<[u32;25],Error> {
    let mut words=present_window(surface,context,notifier,offset,window)?;
    words[18]|=1; // NVC57E SET_NOTIFIER_CONTROL.MODE = WRITE_AWAKEN.
    Ok(words)
}

impl Surface {
    fn stage_word(self,out:&mut [u8],at:usize,rgba:u32) {
        let row=self.width as usize*4;
        let dst=at/row*self.pitch as usize+at%row;
        let bgra=(rgba&0x0000ff00)|((rgba&255)<<16)|((rgba>>16)&255);
        out[dst..dst+4].copy_from_slice(&bgra.to_le_bytes());
    }
    pub fn stage_frame(self,out:&mut [u8],frame:&aluminos_scene::Frame)->Result<(),aluminos_display::Error> {
        if Self::new(self.width,self.height)!=Ok(self) || out.len()!=self.bytes {
            return Err(aluminos_display::Error::InvalidGeometry);
        }
        let info=aluminos_display::DisplayInfo::packed_rgba(self.width,self.height)?;
        aluminos_display::present_words(info,frame,|at,word|self.stage_word(out,at,word))
    }
    pub fn stage_image(self,out:&mut [u8],image:&aluminos_scene::Image)->Result<aluminos_display::Presentation,aluminos_display::Error> {
        if Self::new(self.width,self.height)!=Ok(self) || out.len()!=self.bytes {
            return Err(aluminos_display::Error::InvalidGeometry);
        }
        if image.width()<self.width || image.height()<self.height {
            return Err(aluminos_display::Error::InvalidFrame);
        }
        // Immutable Image already validates source pixels/stride. Convert rows
        // directly: the generic packed-word callback needlessly converted RGB
        // twice and divided every destination pixel offset by the row length.
        let row=self.width as usize*4;
        for (y,destination) in out[..self.pitch as usize*self.height as usize].chunks_exact_mut(self.pitch as usize).enumerate() {
            let source=&image.bytes()[y*image.stride()..y*image.stride()+row];
            match image.format() {
                aluminos_scene::PixelFormat::Rgba8Premultiplied=>{
                    for (dst,src) in destination[..row].chunks_exact_mut(4).zip(source.chunks_exact(4)) {
                        dst.copy_from_slice(&[src[2],src[1],src[0],0]);
                    }
                }
                aluminos_scene::PixelFormat::Bgra8Premultiplied=>{
                    for (dst,src) in destination[..row].chunks_exact_mut(4).zip(source.chunks_exact(4)) {
                        dst.copy_from_slice(&[src[0],src[1],src[2],0]);
                    }
                }
            }
        }
        let copied_bytes=row as u64*u64::from(self.height);
        aluminos_display::record_copy(copied_bytes);
        Ok(aluminos_display::Presentation {copied_bytes})
    }
}

/// Active presentation requests a bounded firmware performance lease. No clock
/// values or thermal/power limits are programmed. R615 MIT ctrl2080internal.h.
#[derive(Default)]
pub struct PerformanceDemand {renew_at:Option<u64>,expires_at:Option<u64>,last:Option<u64>}
impl PerformanceDemand {
    pub const COMMAND:u32=0x20800a9a;
    pub const REQUEST:[u8;8]=[2,0,0,0,2,0,0,0]; // BOOST_TO_MAX, two seconds
    pub fn due(&mut self,now:u64)->Result<bool,Error> {
        if self.last.is_some_and(|last|now<last) {return Err(Error::Clock);}
        self.last=Some(now);
        Ok(self.renew_at.is_none_or(|at|now>=at))
    }
    pub fn can_overlap(&self,now:u64)->bool {
        self.expires_at.is_some_and(|expires|now<expires)
    }
    /// Call only after successful firmware acknowledgement. Renew halfway
    /// through the lease; no presentation means no renewal and natural expiry.
    pub fn acknowledged(&mut self,requested_at:u64)->Result<(),Error> {
        let expires=requested_at.checked_add(2_000_000_000).ok_or(Error::Clock)?;
        self.renew_at=Some(requested_at+1_000_000_000);
        self.expires_at=Some(expires);
        Ok(())
    }
}
