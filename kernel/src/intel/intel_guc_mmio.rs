//! Gen11+ GuC HXG MMIO request/response transport (Intel MIT intel_guc.c).
//! Caller serializes requests and retains the owned GT forcewake/register bus.
#![forbid(unsafe_code)]
use super::intel_guc_upload::Bus;
pub const BASE:u32=0x190240;
pub const NOTIFY:u32=0x1901f0;
pub const MEDIA_NOTIFY: u32 = 0x190304;
#[derive(Debug,PartialEq,Eq)]
pub enum Error<E>{Request,Io(E),Clock,Timeout{last:u32},RetryLimit,Protocol{header:u32},Rejected{header:u32}}

/// A retry response explicitly asks the host to resend. IO errors and timeouts
/// never cause implicit replay. Busy/retry share one deadline and poll budget.
pub fn request<B:Bus>(bus:&mut B,words:&[u32])->Result<u32,Error<B::Fault>>{
    request_at(bus, BASE, NOTIFY, words)
}

pub fn media_request<B: Bus>(bus: &mut B, words: &[u32]) -> Result<u32, Error<B::Fault>> {
    request_at(bus, 0x190310, MEDIA_NOTIFY, words)
}

fn request_at<B: Bus>(bus: &mut B, base: u32, notify: u32, words: &[u32]) -> Result<u32, Error<B::Fault>> {
    if words.is_empty() || words.len()>4 || words[0]>>28!=0{return Err(Error::Request);}
    let start=bus.now_ns();let mut previous=start;let mut polls=0;let mut last=0;
    for _ in 0..3 {
        for (i,word) in words.iter().enumerate(){bus.write(base+i as u32*4,*word).map_err(Error::Io)?;}
        bus.read(base+(words.len() as u32-1)*4).map_err(Error::Io)?;
        bus.publish();
        bus.write(notify,1).map_err(Error::Io)?;
        let mut owned=false;
        loop {
            let now=bus.now_ns();if now<previous{return Err(Error::Clock);}previous=now;
            if now-start>=1_000_000_000 || polls>=100_000{return Err(Error::Timeout{last});}
            polls+=1;
            last=bus.read(base).map_err(Error::Io)?;
            if last>>31==0 {
                if owned{return Err(Error::Protocol{header:last});}
            }else{
                owned=true;
                match (last>>28)&7 {
                    3=>{}, // busy: GuC still owns the response register
                    5=>break,
                    6=>return Err(Error::Rejected{header:last}),
                    7=>return Ok(last&0x0fff_ffff),
                    _=>return Err(Error::Protocol{header:last}),
                }
            }
            bus.relax();
        }
    }
    Err(Error::RetryLimit)
}
