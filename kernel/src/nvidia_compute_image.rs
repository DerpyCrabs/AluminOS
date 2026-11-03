//! Bounded diagnostic transport for NAK-produced code and QMDs. This is not
//! a runtime shader ABI; native NVK will supply owned compiler results directly.
#![forbid(unsafe_code)]
pub const CODE:u64=1<<38;
pub const QMD:u64=0x300000;
pub const RESULT:u64=0x400000;
pub const COUNT:usize=3;
pub const VALUES:[u32;2]=[0x12345678,0x87654321];
pub const MAGIC:&[u8;8]=b"ALNAK001";
#[derive(Debug,PartialEq,Eq)]
pub struct Error;
#[derive(Clone,Copy,Debug)]
pub struct Shader<'a> {pub code:&'a [u8],pub qmd:&'a [u8]}
pub fn parse(bytes:&[u8])->Result<[Shader<'_>;3],Error> {
    if bytes.len()<16 || &bytes[..8]!=MAGIC || word(bytes,8)?!=COUNT as u32 || word(bytes,12)?!=86 {return Err(Error);}
    let mut offset=16;let mut result=[Shader {code:&[],qmd:&[]};3];
    for (i,slot) in result.iter_mut().enumerate() {
        let value=word(bytes,offset)?;let length=word(bytes,offset+4)? as usize;offset+=8;
        if value!=if i==0 {0}else{VALUES[i-1]} || length==0 || length>4096 || length%16!=0 {return Err(Error);}
        let qmd=bytes.get(offset..offset+256).ok_or(Error)?;offset+=256;
        let program=u64::from(word(qmd,48*4)?)|(u64::from(word(qmd,49*4)?&0x1ffff)<<32);
        if program!=CODE+i as u64*4096 || word(qmd,18*4)?&255!=0x30
            || word(qmd,18*4)?>>16!=1 || word(qmd,19*4)?!=0x10001
            || word(qmd,12*4)?!=1 || word(qmd,13*4)?&0xffff!=1 || word(qmd,14*4)?&0xffff!=1 {
            return Err(Error);
        }
        let code=bytes.get(offset..offset+length).ok_or(Error)?;offset+=length;
        *slot=Shader {code,qmd};
    }
    if offset!=bytes.len() || result[0].code==result[1].code || result[1].code==result[2].code || result[0].code==result[2].code {return Err(Error);}
    Ok(result)
}
fn word(bytes:&[u8],offset:usize)->Result<u32,Error> {
    Ok(u32::from_le_bytes(bytes.get(offset..offset+4).ok_or(Error)?.try_into().map_err(|_|Error)?))
}
