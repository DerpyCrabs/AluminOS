//! Validated CPU copy of Intel's GuC KLV hardware configuration table.
//! Key definitions: Intel MIT Mesa intel_hwconfig_types.h. Capacity fields are
//! maximum supported resources, not fuse-derived enabled-engine topology.
#![forbid(unsafe_code)]
pub const MAX_BYTES:usize=65536;
pub const GGTT:u64=0x0500_0000;
#[derive(Debug,PartialEq,Eq)]
pub enum Error{Size,Truncated,Key,Length,Duplicate,Missing}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Summary{pub entries:usize,pub max_slices:u32,pub max_dss:u32,pub max_eus_per_dss:u32}
pub fn inspect(bytes:&[u8])->Result<Summary,Error>{
    if bytes.is_empty() || bytes.len()%4!=0 || bytes.len()>MAX_BYTES{return Err(Error::Size);}
    let word=|at:usize|u32::from_le_bytes(bytes[at..at+4].try_into().unwrap());
    let mut at=0;let mut entries=0;let mut capacity=[None;3];
    while at<bytes.len(){
        if bytes.len()-at<8{return Err(Error::Truncated);}
        let key=word(at);let count=word(at+4) as usize;
        if key==0{return Err(Error::Key);}
        if count==0{return Err(Error::Length);}
        let end=count.checked_mul(4).and_then(|n|at.checked_add(8)?.checked_add(n))
            .filter(|end|*end<=bytes.len()).ok_or(Error::Truncated)?;
        let slot = match key {
            1 => Some(0),
            2 | 70 => Some(1), // MAX_DUAL_SUBSLICES_SUPPORTED (Xe1) or MAX_XECORES (Xe3)
            3 | 71 => Some(2), // MAX_NUM_EU_PER_DSS (Xe1) or MAX_EUS_PER_XECORE (Xe3)
            _ => None,
        };
        if let Some(idx) = slot {
            if count!=1 || word(at+8)==0{return Err(Error::Length);}
            if capacity[idx].replace(word(at+8)).is_some(){return Err(Error::Duplicate);}
        }
        at=end;entries+=1;
    }
    Ok(Summary{entries,max_slices:capacity[0].ok_or(Error::Missing)?,
        max_dss:capacity[1].ok_or(Error::Missing)?,max_eus_per_dss:capacity[2].ok_or(Error::Missing)?})
}
