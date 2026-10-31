//! Actual native I/O on the explicit disposable modern test disk only.
use core::fmt::Write;
use aluminos_block::{BlockDevice,Completion,Error};
use aluminos_virtio::block::Driver;
use crate::virtio_device::Backend;
fn initial(sector:u64,index:usize)->u8{((sector*29+index as u64*7+13)%251) as u8}
fn read(d:&mut Driver<Backend>,sector:u64)->Result<[u8;512],&'static str>{
    d.try_read_sector(sector).map_err(|_|"read submit")?;
    match d.wait_completion(100_000).map_err(|_|"read completion")?{Completion::Read{sector:done,data} if done==sector=>Ok(data),_=>Err("read identity")}
}
pub fn run(d:&mut Driver<Backend>,out:&mut impl Write)->Result<(),&'static str>{
    let (initial_status,reset_readback)=crate::input_handoff::block_status_observation().ok_or("missing actual handoff status")?;
    if (initial_status,reset_readback)!=(0,0){return Err("block handoff status");}
    writeln!(out,"AluminOS: BLOCK handoff initial-status={initial_status} reset-readback={reset_readback} boot1001=unclaimed").map_err(|_|"console")?;
    let geometry=d.geometry();if geometry.sectors!=128 || geometry.read_only!=cfg!(feature="test-block-ro"){return Err("test disk geometry");}
    writeln!(out,"AluminOS: BLOCK geometry sectors={} bytes=512 readonly={}",geometry.sectors,geometry.read_only).map_err(|_|"console")?;
    for sector in [0,geometry.sectors-1]{
        let data=read(d,sector)?;
        if data.iter().enumerate().any(|(i,&b)|b!=initial(sector,i)){return Err("initial sector bytes");}
        writeln!(out,"AluminOS: BLOCK read lba={sector} bytes=512 pattern=verified").map_err(|_|"console")?;
    }
    if d.try_read_sector(geometry.sectors)!=Err(Error::Bounds) || d.try_read_sector(u64::MAX)!=Err(Error::Bounds){return Err("capacity bounds");}
    writeln!(out,"AluminOS: BLOCK bounds end=rejected overflow=rejected").map_err(|_|"console")?;
    let mut input=[0u8;512];for (i,b) in input.iter_mut().enumerate(){*b=(i as u8).wrapping_mul(13).wrapping_add(109);}
    if geometry.read_only {
        if d.try_write_sector(17,&input)!=Err(Error::ReadOnly) || d.poll()!=Ok(None){return Err("read-only mutation");}
        let data=read(d,17)?;if data.iter().enumerate().any(|(i,&b)|b!=initial(17,i)){return Err("read-only disk changed");}
        writeln!(out,"AluminOS: BLOCK readonly write=rejected before-submit").map_err(|_|"console")?;
    } else {
        d.try_write_sector(17,&input).map_err(|_|"write submit")?;input.fill(0xcc);
        if d.try_write_sector(18,&input)!=Err(Error::Busy){return Err("pending write overwritten");}
        if d.wait_completion(100_000).map_err(|_|"write completion")?!=(Completion::Write{sector:17}){return Err("write identity");}
        writeln!(out,"AluminOS: BLOCK write lba=17 submitted=512 busy=preserved completed=512").map_err(|_|"console")?;
        let data=read(d,17)?;
        if data.iter().enumerate().any(|(i,&b)|b!=(i as u8).wrapping_mul(13).wrapping_add(109)){return Err("reread bytes");}
        writeln!(out,"AluminOS: BLOCK reread lba=17 bytes=512 pattern=verified").map_err(|_|"console")?;
    }
    writeln!(out,"AluminOS: BLOCK PASS").map_err(|_|"console")?;Ok(())
}
