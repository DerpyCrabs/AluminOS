//! CTA audio descriptors and HDA 1.0a §7.3.3.34 baseline ELD serialization.
//! Wire facts: Intel HDA specification and NVIDIA MIT modeset/timing/edid.h.
use alloc::vec::Vec;
use crate::edid::Error;
#[derive(Debug,Default)]
pub struct Audio {
    digital:bool, identity:[u8;4], name:Vec<u8>, revision:u8,
    basic:bool, speakers:u8, supports_ai:bool, descriptors:Vec<[u8;3]>,
}
#[derive(Clone,Copy)]
pub enum Connection {Hdmi,DisplayPort}
#[derive(Debug,PartialEq,Eq)]
pub enum EldError {NoAudio,Capacity}
#[derive(Debug)]
pub struct Eld {bytes:[u8;80],len:usize}
impl Eld {pub fn bytes(&self)->&[u8]{&self.bytes[..self.len]}}
impl Audio {
    pub(crate) fn from_base(base:&[u8])->Self {
        let mut audio=Self{digital:base[20]&0x80!=0,identity:base[8..12].try_into().unwrap(),..Self::default()};
        for d in base[54..126].chunks_exact(18) {
            if d[..5]==[0,0,0,0xfc,0] {
                let text=&d[5..18];let end=text.iter().position(|&v|v==10 || v==0).unwrap_or(text.len());
                let mut end=end;while end>0 && text[end-1]==b' ' {end-=1;}
                audio.name.extend_from_slice(&text[..end]);break;
            }
        }
        audio
    }
    pub(crate) fn cta_header(&mut self,revision:u8,flags:u8){
        self.revision=self.revision.max(revision.min(7));self.basic|=flags&0x40!=0;
    }
    pub(crate) fn block(&mut self,tag:u8,data:&[u8])->Result<(),Error>{
        match tag {
            1=>{
                if data.is_empty() || data.len()%3!=0{return Err(Error::Extension);}
                for bytes in data.chunks_exact(3) {
                    let sad:[u8;3]=bytes.try_into().unwrap();
                    if sad[0]&0x80!=0 || sad[0]&0x78==0 || sad[1]&0x80!=0 {return Err(Error::Extension);}
                    if sad[0]&0x78==8 && (sad[1]==0 || sad[2]&7==0 || sad[2]&!7!=0){return Err(Error::Extension);}
                    if !self.descriptors.contains(&sad){self.descriptors.push(sad);}
                }
            }
            4=>{
                if data.len()!=3{return Err(Error::Extension);}
                self.speakers|=data[0]&0x7f;
            }
            3 if data.len()>=6 && data[..3]==[3,12,0]=>{self.supports_ai|=data[5]&0x80!=0;}
            _=>{},
        }
        Ok(())
    }
    pub fn maximum_rate_code(&self)->u32 {
        let rates=self.descriptors.iter().fold(if self.basic{7u8}else{0},|mask,s|mask|s[1]);
        if rates==0{0}else{8-rates.leading_zeros()}
    }
    pub fn descriptors(&self)->&[[u8;3]]{&self.descriptors}
    pub fn supports_pcm(&self,channels:u8,rate:u32,bits:u8)->bool{
        if !self.digital || channels==0 || channels>8{return false;}
        let rate_bit=match rate {32000=>1,44100=>2,48000=>4,88200=>8,96000=>16,176400=>32,192000=>64,_=>return false};
        let size_bit=match bits {16=>1,20=>2,24=>4,_=>return false};
        if self.basic && channels<=2 && rate_bit<=4 && bits==16{return true;}
        self.descriptors.iter().any(|s|s[0]&0x78==8 && (s[0]&7)+1>=channels && s[1]&rate_bit!=0 && s[2]&size_bit!=0)
    }
    /// Only advertised capabilities are exported. Basic Audio advertises the
    /// mandatory stereo 16-bit 32/44.1/48 kHz PCM set even without an Audio block.
    /// Port identity comes from the display owner; no monitor-specific pin table.
    pub fn eld(&self,connection:Connection,port:[u8;8])->Result<Eld,EldError>{
        if !self.digital || (!self.basic && self.descriptors.is_empty()){return Err(EldError::NoAudio);}
        let mut descriptors=self.descriptors.clone();
        if self.basic && !descriptors.iter().any(|s|s[0]&0x78==8 && s[0]&7>=1 && s[1]&7==7 && s[2]&1!=0){
            descriptors.push([9,7,1]);
        }
        let len=(20+self.name.len()+descriptors.len()*3).div_ceil(4)*4;
        if descriptors.len()>15 || len>80{return Err(EldError::Capacity);}
        let mut eld=Eld{bytes:[0;80],len};
        eld.bytes[0]=2<<3;
        eld.bytes[2]=((len-4)/4) as u8;
        eld.bytes[4]=(self.revision<<5)|self.name.len() as u8;
        eld.bytes[5]=(descriptors.len() as u8)<<4 | match connection{Connection::Hdmi=>0,Connection::DisplayPort=>4}
            | if self.supports_ai{2}else{0};
        eld.bytes[7]=self.speakers;
        eld.bytes[8..16].copy_from_slice(&port);
        eld.bytes[16..20].copy_from_slice(&self.identity);
        eld.bytes[20..20+self.name.len()].copy_from_slice(&self.name);
        for (i,sad) in descriptors.iter().enumerate(){let at=20+self.name.len()+3*i;eld.bytes[at..at+3].copy_from_slice(sad);}
        Ok(eld)
    }
}
