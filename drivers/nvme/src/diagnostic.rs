//! Opt-in disposable-image workload; never selected by device discovery alone.
use crate::{Error,Result,identify::Namespace};
pub const REQUEST:&[u8]=b"disposable-nvme-write-v1\n";
pub const FAULT_REQUEST:&[u8]=b"disposable-nvme-fault-v1\n";
pub const WRITE_FAULT_REQUEST:&[u8]=b"disposable-nvme-write-fault-v1\n";
pub const FLUSH_FAULT_REQUEST:&[u8]=b"disposable-nvme-flush-fault-v1\n";
pub const CANCEL_REQUEST:&[u8]=b"disposable-nvme-cancel-v1\n";
pub const TIMEOUT_REQUEST:&[u8]=b"disposable-nvme-timeout-v1\n";
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Fault {Read,Write,Flush,Cancel,Timeout}
pub fn fault(bytes:Option<&[u8]>)->Option<Fault> {
    match bytes {Some(b) if b==FAULT_REQUEST=>Some(Fault::Read),Some(b) if b==WRITE_FAULT_REQUEST=>Some(Fault::Write),Some(b) if b==FLUSH_FAULT_REQUEST=>Some(Fault::Flush),Some(b) if b==CANCEL_REQUEST=>Some(Fault::Cancel),Some(b) if b==TIMEOUT_REQUEST=>Some(Fault::Timeout),_=>None}
}
pub const SECTORS:u64=16384;
pub const CYCLES:u8=32;
pub const BYTES:usize=8192;
pub fn requested(bytes:Option<&[u8]>)->Option<bool> {
    match bytes {None=>Some(false),Some(b) if b==REQUEST || fault(Some(b)).is_some()=>Some(true),_=>None}
}
pub fn admit(serial:&[u8],namespaces:&[Namespace])->Result<()> {
    if serial.len()!=20 || !serial.starts_with(b"ALUMINOS-NVME-TEST")
        || serial[18..].iter().any(|&b|b!=b' ') || namespaces.len()!=2 {return Err(Error::Unsupported);}
    for (ns,(id,block)) in namespaces.iter().zip([(1,512),(9,4096)]) {
        if ns.id()!=id || ns.block_bytes()!=block || ns.sectors()!=SECTORS || ns.read_only() {return Err(Error::Unsupported);}
    }
    Ok(())
}
pub fn sector(slot:usize)->u64 {128+slot as u64*16}
pub fn fill(nsid:u32,cycle:u8,slot:usize,bytes:&mut [u8]) {
    for (i,byte) in bytes.iter_mut().enumerate() {*byte=((nsid as usize*17+cycle as usize*29+slot*7+i)%251) as u8;}
}
pub fn verify(nsid:u32,cycle:u8,slot:usize,bytes:&[u8])->bool {
    bytes.len()==BYTES && bytes.iter().enumerate().all(|(i,&b)|b==((nsid as usize*17+cycle as usize*29+slot*7+i)%251) as u8)
}

/// Compare one PRP-list transfer with independent direct-PRP reads of the
/// same LBAs. The namespace owner must exclude concurrent writers.
pub fn verify_list_read(mut read:impl FnMut(u64,u32)->Result<alloc::vec::Vec<u8>>)->Result<alloc::vec::Vec<u8>> {
    let large=read(0,32)?;
    if large.len()!=16384 {return Err(Error::Completion);}
    for (page,expected) in large.chunks_exact(4096).enumerate() {
        if read(page as u64*8,8)?.as_slice()!=expected {return Err(Error::Completion);}
    }
    Ok(large)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ns(id:u32,shift:u8)->Namespace {
        let mut b=[0;4096];let blocks=SECTORS/(1u64<<(shift-9));
        b[..8].copy_from_slice(&blocks.to_le_bytes());b[8..16].copy_from_slice(&blocks.to_le_bytes());b[130]=shift;
        Namespace::parse(id,&b).unwrap()
    }
    #[test]
    fn write_probe_requires_explicit_request_and_exact_disposable_geometry() {
        assert_eq!(requested(Some(TIMEOUT_REQUEST)),Some(true));
        assert_eq!(fault(Some(TIMEOUT_REQUEST)),Some(Fault::Timeout));
        assert_eq!(requested(Some(CANCEL_REQUEST)),Some(true));
        assert_eq!(fault(Some(CANCEL_REQUEST)),Some(Fault::Cancel));
        assert_eq!(requested(Some(FLUSH_FAULT_REQUEST)),Some(true));
        assert_eq!(fault(Some(FLUSH_FAULT_REQUEST)),Some(Fault::Flush));
        assert_eq!(requested(Some(WRITE_FAULT_REQUEST)),Some(true));
        assert_eq!(fault(Some(WRITE_FAULT_REQUEST)),Some(Fault::Write));
        assert_eq!(fault(Some(FAULT_REQUEST)),Some(Fault::Read));
        assert_eq!(fault(Some(REQUEST)),None);
        assert_eq!(requested(Some(FAULT_REQUEST)),Some(true));assert_eq!(requested(None),Some(false));assert_eq!(requested(Some(REQUEST)),Some(true));
        for bytes in [&b""[..],&b"1"[..],&b"disposable-nvme-write-v1"[..]] {assert_eq!(requested(Some(bytes)),None);}
        let serial=b"ALUMINOS-NVME-TEST  ";let names=[ns(1,9),ns(9,12)];
        assert_eq!(admit(serial,&names),Ok(()));assert!(admit(serial,&[names[1],names[0]]).is_err());
        assert!(admit(b"REAL-SSD            ",&names).is_err());assert!(admit(serial,&names[..1]).is_err());
        assert!(admit(serial,&[ns(1,9),ns(9,9)]).is_err());
    }
    #[test]
    fn write_patterns_distinguish_generation_namespace_slot_and_every_byte() {
        let mut data=[0;BYTES];
        for id in [1,9] {for cycle in 0..CYCLES {for slot in 0..2 {
            fill(id,cycle,slot,&mut data);assert!(verify(id,cycle,slot,&data));
            assert!(!verify(id,cycle.wrapping_add(1),slot,&data));assert!(!verify(id,cycle,1-slot,&data));
            data[4096]^=1;assert!(!verify(id,cycle,slot,&data));
            let namespace=ns(id,if id==1{9}else{12});assert!(namespace.range(sector(slot),16,BYTES as u64).is_ok());
        }}}
    }
}
