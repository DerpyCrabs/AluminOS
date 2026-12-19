//! Original bounded C7B5 round-trip submission for the native bring-up test.
//! Wire facts: NVIDIA MIT class/clc56f.h and class/clc7b5.h, R615.
#![forbid(unsafe_code)]

pub const BYTES: usize = 65536;
pub const VRAM: u64 = 0x200000;
pub const FIFO: u64 = 0x220000;
pub const PUSH: u64 = 0x221000;
// Native probe exercises nonzero indices at every directory level, and
// crosses a 2 MiB leaf boundary. Command pointers remain in the low arena.
pub const INPUT: u64 = (1<<47)+(1<<38)+(1<<29)+0x5f8000;
pub const OUTPUT: u64 = INPUT + BYTES as u64;
pub const FENCE: u64 = OUTPUT + BYTES as u64;
pub const FENCE_VALUE: u32 = 0xa2000001;
#[derive(Debug,PartialEq,Eq)]
pub enum Error { Class, Address, Length }
fn header(method:u32,count:u32)->u32 {(1<<29)|(count<<16)|(method>>2)}

/// GPU virtual extents only; numeric validation does not grant DMA ownership.
#[derive(Clone,Copy,Debug)]
pub struct CopyRect {
    pub source:u64, pub destination:u64,
    pub source_pitch:u32, pub destination_pitch:u32,
    pub row_bytes:u32, pub rows:u32,
}
#[derive(Clone,Copy,Debug)]
pub struct Fence {pub address:u64,pub value:u32,pub interrupt:bool}

/// One ordered pitched copy. A batch may omit completion on intermediate
/// rectangles and request one system-visible semaphore/IRQ on its last copy.
/// Reprogram every geometry field so commands do not depend on prior transfers.
pub fn copy_rect(class_engine:u32,rect:CopyRect,fence:Option<Fence>)->Result<[u32;17],Error> {
    if class_engine&0xffff!=0xc7b5 || class_engine>>16>=31 {return Err(Error::Class);}
    if rect.row_bytes==0 || rect.rows==0 || rect.source_pitch<rect.row_bytes || rect.destination_pitch<rect.row_bytes {
        return Err(Error::Length);
    }
    let extent=|base:u64,pitch:u32| {
        let bytes=u64::from(rect.rows-1)*u64::from(pitch)+u64::from(rect.row_bytes);
        base.checked_add(bytes).filter(|&end|base!=0 && end<=1<<49).ok_or(Error::Address)
    };
    let source_end=extent(rect.source,rect.source_pitch)?;
    let destination_end=extent(rect.destination,rect.destination_pitch)?;
    if rect.source<destination_end && rect.destination<source_end {return Err(Error::Address);}
    let (address,value,release)=if let Some(f)=fence {
        if f.address==0 || f.address&3!=0 || f.address.checked_add(4).is_none_or(|end|end>1<<49)
            || (f.address<source_end && rect.source<f.address+4)
            || (f.address<destination_end && rect.destination<f.address+4) {return Err(Error::Address);}
        (f.address,f.value,8|if f.interrupt {64} else {0})
    } else {(0,0,0)};
    Ok([header(0,1),class_engine,
        header(0x400,8),(rect.source>>32) as u32,rect.source as u32,
        (rect.destination>>32) as u32,rect.destination as u32,
        rect.source_pitch,rect.destination_pitch,rect.row_bytes,rect.rows,
        header(0x240,3),(address>>32) as u32,address as u32,value,
        header(0x300,1),0x386|release])
}
/// Copy through an already-bound CE subchannel without changing its object.
pub fn copy_methods(subchannel:u32,rect:CopyRect)->Result<[u32;15],Error> {
    if subchannel>7 {return Err(Error::Class);}
    let encoded=copy_rect(0xc7b5,rect,None)?;
    let mut words=[0;15];words.copy_from_slice(&encoded[2..]);
    for index in [0,9,13] {words[index]|=subchannel<<13;}
    Ok(words)
}

/// Largest whole64KiB scrub fitting C7B5 LINE_LENGTH_IN (R615
/// ce_utils_sizes.h CE_MAX_BYTES_PER_LINE=0xffffffff).
pub const SCRUB_MAX_BYTES:u64=0xffff0000;
/// Bounded raw-mode scrub candidate derived from R615 channelFillCePb and
/// channelPushMethod. Destination remains virtual; caller owns the whole
/// extent and must append release/flush and retain backing through retirement.
/// DISABLE_PLC is intentional for scrub, not ordinary image clear/copy.
/// This encoder alone does not qualify compressed metadata initialization.
pub fn scrub_virtual(class_engine:u32,subchannel:u32,destination:u64,bytes:u64)->Result<[u32;13],Error> {
    if class_engine&65535!=0xc7b5 || class_engine>>16>=31 || subchannel>7 {return Err(Error::Class);}
    if bytes==0 || bytes&65535!=0 || bytes>SCRUB_MAX_BYTES {return Err(Error::Length);}
    if destination==0 || destination&65535!=0 || destination.checked_add(bytes).is_none_or(|end|end>1<<49) {
        return Err(Error::Address);
    }
    let sub=subchannel<<13;
    // Method-only stream: owner must retain its queried CE binding.
    Ok([header(0x700,1)|sub,0,
        header(0x708,1)|sub,4,
        header(0x264,1)|sub,0,
        header(0x408,2)|sub,(destination>>32) as u32,destination as u32,
        header(0x418,1)|sub,bytes as u32,
        header(0x300,1)|sub,0x04000582])
}

/// Kernel-owned plain VRAM initialization only. Physical mode bypasses GPU
/// VA translation: the caller must retain an admitted, registered local lease
/// and append SYS release plus FIFO retirement before publishing any consumer.
/// NVIDIA clc7b5.h: SET_DST_PHYS_MODE LOCAL_FB=0, LAUNCH_DMA DST_TYPE bit13.
pub fn scrub_physical(class_engine:u32,subchannel:u32,destination:u64,bytes:u64)->Result<[u32;13],Error> {
    if destination.checked_add(bytes).is_none_or(|end|end>1<<37) {return Err(Error::Address);}
    let mut words=scrub_virtual(class_engine,subchannel,destination,bytes)?;
    words[12]|=1<<13;
    Ok(words)
}

/// Release all earlier copies on a selected subchannel without performing an
/// extra data transfer. SYS flush makes the one-word fence visible to the CPU.
#[allow(dead_code)]
pub fn release(class_engine:u32,subchannel:u32,address:u64,value:u32)->Result<[u32;8],Error> {
    if class_engine&65535!=0xc7b5 || class_engine>>16>=31 || subchannel>7 {return Err(Error::Class);}
    if address==0 || address&3!=0 || address.checked_add(4).is_none_or(|end|end>1<<49) {return Err(Error::Address);}
    let sub=subchannel<<13;
    Ok([header(0,1)|sub,class_engine,header(0x240,3)|sub,(address>>32) as u32,address as u32,value,
        header(0x300,1)|sub,4|8])
}

/// Exercise the same rectangle encoder used for UI uploads, including multi-line
/// mode. Only the last copy releases the completion semaphore and IRQ.
pub fn round_trip(class_engine:u32)->Result<[u32;32],Error> {
    let first=copy_rect(class_engine,CopyRect {source:INPUT,destination:VRAM,
        source_pitch:256,destination_pitch:256,row_bytes:256,rows:256},None)?;
    let second=copy_rect(class_engine,CopyRect {source:VRAM,destination:OUTPUT,
        source_pitch:256,destination_pitch:256,row_bytes:256,rows:256},
        Some(Fence {address:FENCE,value:FENCE_VALUE,interrupt:true}))?;
    let mut words=[0;32];words[..17].copy_from_slice(&first);words[17..].copy_from_slice(&second[2..]);Ok(words)
}

/// GPFIFO command pointers have a 40-bit field, independently of the 49-bit
/// GPU data addresses carried by CE methods. Length is in dwords.
pub fn entry(address:u64,words:usize)->Result<[u32;2],Error> {
    if words==0 || words>1024 {return Err(Error::Length);}
    if address==0 || address&3!=0 || address.checked_add((words*4) as u64).is_none_or(|end|end>1<<40) {
        return Err(Error::Address);
    }
    Ok([address as u32,((address>>32) as u32)|((words as u32)<<10)])
}

/// Deliberately unmapped source in the owned GPU VA region; destination and
/// all physical-mode prohibitions remain identical to the valid submission.
pub const FAULT_INPUT:u64=0x300000;
pub fn unmapped_read(class_engine:u32)->Result<[u32;32],Error> {
    let mut words=round_trip(class_engine)?;
    words[3]=(FAULT_INPUT>>32) as u32;words[4]=FAULT_INPUT as u32;
    Ok(words)
}
#[derive(Debug,PartialEq,Eq)]
pub enum CompletionError<E> {Read(E),Clock,Timeout {fence:u32,polls:u32,elapsed_ns:u64}}
/// Bound a missing completion by both elapsed time and observation count.
/// A backward clock is an error; a frozen clock cannot cause an infinite wait.
pub fn wait_fence<E>(mut read:impl FnMut()->Result<u32,E>,mut now:impl FnMut()->u64,
    timeout_ns:u64,max_polls:u32)->Result<(),CompletionError<E>> {
    wait_value(&mut read,&mut now,FENCE_VALUE,timeout_ns,max_polls)
}
pub fn wait_value<E>(mut read:impl FnMut()->Result<u32,E>,mut now:impl FnMut()->u64,
    expected:u32,timeout_ns:u64,max_polls:u32)->Result<(),CompletionError<E>> {
    let start=now();let mut previous=start;let mut fence=0;let mut elapsed_ns=0;
    for polls in 1..=max_polls {
        fence=read().map_err(CompletionError::Read)?;
        let time=now();
        if time<previous {return Err(CompletionError::Clock);}previous=time;
        elapsed_ns=time-start;
        if fence==expected {return Ok(());}
        if elapsed_ns>=timeout_ns {return Err(CompletionError::Timeout {fence,polls,elapsed_ns});}
        core::hint::spin_loop();
    }
    Err(CompletionError::Timeout {fence,polls:max_polls,elapsed_ns})
}

/// A bounded equality observation that can survive a scheduler return. One
/// poll reads no hardware itself and never spins. A terminal result is sticky.
#[derive(Debug)]
pub struct ValueCompletion {
    expected:u32, start:u64, previous:u64, timeout:u64, remaining:u32,
    terminal:bool,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum PollError {Clock,Timeout,Terminal}
impl ValueCompletion {
    pub fn new(expected:u32,now:u64,timeout:u64,budget:u32)->Self {
        Self {expected,start:now,previous:now,timeout,remaining:budget,terminal:false}
    }
    pub fn poll(&mut self,value:u32,now:u64)->Result<bool,PollError> {
        if self.terminal {return Err(PollError::Terminal);}
        self.terminal=true;
        if now<self.previous {return Err(PollError::Clock);}
        self.previous=now;
        if self.remaining==0 {return Err(PollError::Timeout);}
        self.remaining-=1;
        if value==self.expected {return Ok(true);}
        if now-self.start>=self.timeout || self.remaining==0 {return Err(PollError::Timeout);}
        self.terminal=false;Ok(false)
    }
}
