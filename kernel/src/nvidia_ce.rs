//! Original bounded C7B5 round-trip submission for the native bring-up test.
//! Wire facts: NVIDIA MIT class/clc56f.h and class/clc7b5.h, R615.
#![forbid(unsafe_code)]

pub const BYTES: usize = 65536;
pub const VRAM: u64 = 0x200000;
pub const FIFO: u64 = 0x220000;
pub const PUSH: u64 = 0x221000;
pub const INPUT: u64 = 0x240000;
pub const OUTPUT: u64 = 0x250000;
pub const FENCE: u64 = 0x260000;
pub const FENCE_VALUE: u32 = 0xa2000001;
#[derive(Debug,PartialEq,Eq)]
pub enum Error { Class, Address, Length }
fn header(method:u32,count:u32)->u32 {(1<<29)|(count<<16)|(method>>2)}

/// Both transfers are virtual, non-pipelined, pitch-linear and system-flushed.
/// Only the final transfer releases the one-word semaphore and nonblocking IRQ.
pub fn round_trip(class_engine:u32)->Result<[u32;24],Error> {
    if class_engine&0xffff!=0xc7b5 || class_engine>>16>=31 {return Err(Error::Class);}
    Ok([header(0,1),class_engine,
        header(0x400,4),0,INPUT as u32,0,VRAM as u32,
        header(0x418,1),BYTES as u32,header(0x300,1),0x186,
        header(0x400,4),0,VRAM as u32,0,OUTPUT as u32,
        header(0x418,1),BYTES as u32,
        header(0x240,3),0,FENCE as u32,FENCE_VALUE,
        header(0x300,1),0x1ce])
}

/// GPFIFO points into our 40-bit DMA VA contract; length is in dwords.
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
pub fn unmapped_read(class_engine:u32)->Result<[u32;24],Error> {
    let mut words=round_trip(class_engine)?;
    words[4]=FAULT_INPUT as u32;
    Ok(words)
}
#[derive(Debug,PartialEq,Eq)]
pub enum CompletionError<E> {Read(E),Clock,Timeout {fence:u32,polls:u32,elapsed_ns:u64}}
/// Bound a missing completion by both elapsed time and observation count.
/// A backward clock is an error; a frozen clock cannot cause an infinite wait.
pub fn wait_fence<E>(mut read:impl FnMut()->Result<u32,E>,mut now:impl FnMut()->u64,
    timeout_ns:u64,max_polls:u32)->Result<(),CompletionError<E>> {
    let start=now();let mut previous=start;let mut fence=0;let mut elapsed_ns=0;
    for polls in 1..=max_polls {
        fence=read().map_err(CompletionError::Read)?;
        let time=now();
        if time<previous {return Err(CompletionError::Clock);}previous=time;
        elapsed_ns=time-start;
        if fence==FENCE_VALUE {return Ok(());}
        if elapsed_ns>=timeout_ns {return Err(CompletionError::Timeout {fence,polls,elapsed_ns});}
        core::hint::spin_loop();
    }
    Err(CompletionError::Timeout {fence,polls:max_polls,elapsed_ns})
}
