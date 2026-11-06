//! Bounded EDID 1.x decoding, independent of GPU and operating-system APIs.
//! Wire layout reference: NVIDIA MIT modeset/timing/edid.h (R615).
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error { Length, Header, Version, Checksum, Extension, Timing }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    pub pixel_clock_hz:u32,
    pub width:u32, pub height:u32,
    pub htotal:u32, pub vtotal:u32,
    pub hsync_start:u32, pub hsync_end:u32,
    pub vsync_start:u32, pub vsync_end:u32,
    pub hsync_positive:bool, pub vsync_positive:bool,
}
impl Timing {
    pub fn refresh_millihz(self)->Option<u32> {
        let value=(u64::from(self.pixel_clock_hz)*1000).checked_div(u64::from(self.htotal)*u64::from(self.vtotal))?;
        u32::try_from(value).ok()
    }
}
#[derive(Debug)]
pub struct Edid {
    pub audio:crate::edid_audio::Audio,
    pub digital:bool,
    pub hdmi:bool,
    pub preferred:Option<Timing>,
    pub detailed:Vec<Timing>,
    pub cta:Vec<Timing>,
}
/// Progressive separate-sync timings are representable by the initial native
/// display path. Other valid descriptor types remain unsupported, never guessed.
fn detailed(b:&[u8])->Result<Option<Timing>,Error> {
    let clock=u32::from(u16::from_le_bytes([b[0],b[1]]))*10_000;
    if clock==0 || b[17]&0xe1!=0 || b[17]&0x18!=0x18 || b[15]!=0 || b[16]!=0 {return Ok(None);}
    let width=u32::from(b[2])|(u32::from(b[4]&0xf0)<<4);
    let hb=u32::from(b[3])|(u32::from(b[4]&15)<<8);
    let height=u32::from(b[5])|(u32::from(b[7]&0xf0)<<4);
    let vb=u32::from(b[6])|(u32::from(b[7]&15)<<8);
    let ho=u32::from(b[8])|(u32::from(b[11]&0xc0)<<2);
    let hw=u32::from(b[9])|(u32::from(b[11]&0x30)<<4);
    let vo=u32::from(b[10]>>4)|(u32::from(b[11]&0x0c)<<2);
    let vw=u32::from(b[10]&15)|(u32::from(b[11]&3)<<4);
    if width==0 || height==0 || ho==0 || vo==0 || hw==0 || vw==0 || ho+hw>hb || vo+vw>vb {
        return Err(Error::Timing);
    }
    Ok(Some(Timing {pixel_clock_hz:clock,width,height,htotal:width+hb,vtotal:height+vb,
        hsync_start:width+ho,hsync_end:width+ho+hw,vsync_start:height+vo,vsync_end:height+vo+vw,
        hsync_positive:b[17]&2!=0,vsync_positive:b[17]&4!=0}))
}
impl Edid {
    /// Includes every declared extension and its checksum. The 2 KiB bound is
    /// the present RM transport limit, not a monitor identity or mode policy.
    pub fn parse(bytes:&[u8])->Result<Self,Error> {
        if bytes.len()<128 || bytes.len()>2048 || bytes.len()%128!=0 {return Err(Error::Length);}
        if bytes[..8]!=[0,255,255,255,255,255,255,0] {return Err(Error::Header);}
        if bytes[18]!=1 || !(3..=4).contains(&bytes[19]) {return Err(Error::Version);}
        if (usize::from(bytes[126])+1)*128!=bytes.len() {return Err(Error::Length);}
        for block in bytes.chunks_exact(128) {
            if block.iter().fold(0u8,|sum,b|sum.wrapping_add(*b))!=0 {return Err(Error::Checksum);}
        }
        let mut result=Self {audio:crate::edid_audio::Audio::from_base(bytes),digital:bytes[20]&0x80!=0,hdmi:false,preferred:None,detailed:Vec::new(),cta:Vec::new()};
        for (i,descriptor) in bytes[54..126].chunks_exact(18).enumerate() {
            if let Some(mode)=detailed(descriptor)? {
                if i==0 && bytes[24]&2!=0 {result.preferred=Some(mode);}
                if !result.detailed.contains(&mode) {result.detailed.push(mode);}
            }
        }
        for block in bytes[128..].chunks_exact(128) {
            if block[0]!=2 {continue;}
            result.audio.cta_header(block[1],block[3]);
            let start=usize::from(block[2]);
            if start==0 {continue;}
            if !(4..=127).contains(&start) {return Err(Error::Extension);}
            let mut at=4;
            while at<start {
                let tag=block[at]>>5;let length=usize::from(block[at]&31);
                let end=at+1+length;
                if end>start {return Err(Error::Extension);}
                result.audio.block(tag,&block[at+1..end])?;
                if tag==2 {
                    for &svd in &block[at+1..end] {
                        if let Some(mode)=cta_timing(svd) {
                            if !result.cta.contains(&mode) {result.cta.push(mode);}
                        }
                    }
                }
                if tag==3 {
                    if length<3 {return Err(Error::Extension);}
                    // HDMI Licensing VSDB: IEEE OUI 00-0c-03, little endian,
                    // followed by the two-byte source physical address.
                    if block[at+1..at+4]==[3,12,0] {
                        if length<5 {return Err(Error::Extension);}
                        result.hdmi=result.digital;
                    }
                }
                at=end;
            }
            for descriptor in block[start..127].chunks_exact(18) {
                if let Some(mode)=detailed(descriptor)? {
                    if !result.detailed.contains(&mode) {result.detailed.push(mode);}
                }
            }
        }
        Ok(result)
    }
}

/// Progressive CTA VICs; wire timing facts from MIT NVIDIA R615 nvt_edidext_861.c.
/// The EDID parser admits these only when advertised in a Video Data Block.
/// Explicit mode policy may also reference this table; unknown and interlaced
/// VICs remain unsupported. No timing depends on a monitor identity.
pub fn cta_timing(svd:u8)->Option<Timing> {
    let (clock,w,h,ht,vt,hf,hs,vf,vs,positive)=match svd&127 {
        1=>(25_175_000,640,480,800,525,16,96,10,2,false),
        2|3=>(27_000_000,720,480,858,525,16,62,9,6,false),
        4=>(74_250_000,1280,720,1650,750,110,40,5,5,true),
        16=>(148_500_000,1920,1080,2200,1125,88,44,4,5,true),
        17|18=>(27_000_000,720,576,864,625,12,64,5,5,false),
        19=>(74_250_000,1280,720,1980,750,440,40,5,5,true),
        31=>(148_500_000,1920,1080,2640,1125,528,44,4,5,true),
        47=>(148_500_000,1280,720,1650,750,110,40,5,5,true),
        _=>return None,
    };
    Some(Timing {pixel_clock_hz:clock,width:w,height:h,htotal:ht,vtotal:vt,
        hsync_start:w+hf,hsync_end:w+hf+hs,vsync_start:h+vf,vsync_end:h+vf+vs,
        hsync_positive:positive,vsync_positive:positive})
}
