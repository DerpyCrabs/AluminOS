//! Root-GT Xe-LPG fuse discovery for the admitted 8086:7d51 device.
//! Linux i915 xehp_sseu_info_init: one geometry/compute fuse register,
//! two EUs per EU-enable bit. HWCONFIG maxima are not enabled masks.
#![forbid(unsafe_code)]
use super::intel_hwconfig::Summary;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Raw{pub gmd:u32,pub geometry:u32,pub compute:u32,pub eu:u32}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Topology{
    pub raw:Raw,pub arch:u16,pub release:u8,pub step:u8,
    pub geometry_dss:u32,pub compute_dss:u32,pub eu_mask:u16,pub total_eus:u32,
}
#[derive(Debug,PartialEq,Eq)]
pub enum Error{Identity,Unreadable,Empty,Capacity}
pub fn inspect(id:u16,raw:Raw,limits:Summary)->Result<Topology,Error>{
    if id!=0x7d51{return Err(Error::Identity);}
    if [raw.gmd,raw.geometry,raw.compute,raw.eu].contains(&u32::MAX){return Err(Error::Unreadable);}
    let arch=(raw.gmd>>22) as u16;
    if arch!=12{return Err(Error::Identity);}
    let enabled=raw.geometry|raw.compute;
    let bits=raw.eu&255;
    if raw.geometry==0 || raw.compute==0 || bits==0{return Err(Error::Empty);}
    let mut eu_mask=0u16;
    for pair in 0..8 {if bits&(1<<pair)!=0 {eu_mask|=3<<(pair*2);}}
    // MAX_DUAL_SUBSLICES_SUPPORTED is device-wide. Mesa divides it by
    // max_slices when deriving its per-slice layout; do not multiply it here.
    if limits.max_slices==0 || limits.max_eus_per_dss>16
        || eu_mask.count_ones()>limits.max_eus_per_dss
        || enabled.count_ones()>limits.max_dss {return Err(Error::Capacity);}
    Ok(Topology{raw,arch,release:((raw.gmd>>14)&255) as u8,step:(raw.gmd&63) as u8,
        geometry_dss:raw.geometry.count_ones(),compute_dss:raw.compute.count_ones(),
        eu_mask,total_eus:enabled.count_ones()*eu_mask.count_ones()})
}
