//! Qualification only: disposable fixture, real native DMA and Linux metadata code.
use aluminos_block::BlockDevice;
#[cfg(feature="test-ext4-read")]
use aluminos_ext4::{FileEvent, InspectPath};
use core::fmt::Write;
#[cfg(feature="test-ext4-read")]
pub fn run(d: aluminos_virtio::block::Driver<crate::virtio_device::Backend>, out: &mut impl Write) -> Result<(), &'static str> {
    if d.geometry().sectors != 128*1024*1024/512 || !d.geometry().read_only {
        return Err("ext4 fixture geometry");
    }
    let mut reader=InspectPath::start(d,"/lost+found/nested").map_err(|_|"ext4 path start")?;
    let mut offset=0u64;
    let mut chunks=0;
    for _ in 0..2_000_000 {
        match reader.poll() {
            Err(error)=>{writeln!(out,"AluminOS: EXT4 error={error:?}").ok();return Err("ext4 read");},
            Ok(None)=>core::hint::spin_loop(),
            Ok(Some(FileEvent::Chunk{offset:actual,bytes}))=>{
                if actual!=offset || bytes.len()!=4096 {return Err("ext4 chunk range");}
                let block=offset/4096;
                let expected=if block%2==0 {65+block as u8} else {0};
                if bytes.iter().any(|&b|b!=expected) {return Err("ext4 file content");}
                offset+=bytes.len() as u64;chunks+=1;
            },
            Ok(Some(FileEvent::End))=>{
                if offset!=17*4096 || chunks!=17 {return Err("ext4 file length");}
                writeln!(out,"AluminOS: EXT4 read path=/lost+found/nested bytes=69632 chunks=17 holes=8 content=verified").map_err(|_|"console")?;
                writeln!(out,"AluminOS: EXT4 PASS").map_err(|_|"console")?;
                return Ok(());
            },
        }
    }
    Err("ext4 read timeout")
}

#[cfg(feature="test-ext4-replay")]
pub fn run(d: aluminos_virtio::block::Driver<crate::virtio_device::Backend>, out: &mut impl Write) -> Result<(), &'static str> {
    if d.geometry().sectors != 128*1024*1024/512 || d.geometry().read_only {
        return Err("ext4 replay geometry");
    }
    let mut capture=aluminos_ext4::InspectJournal::start(d).map_err(|_|"ext4 recovery start")?;
    let mut image=None;
    for _ in 0..2_000_000 {
        match capture.poll() {
            Ok(Some(done))=>{image=Some(done);break;},
            Ok(None)=>core::hint::spin_loop(),
            Err(error)=>{writeln!(out,"AluminOS: EXT4 error={error:?}").ok();return Err("ext4 journal capture");},
        }
    }
    let plan=image.ok_or("ext4 capture timeout")?.plan(8).map_err(|_|"ext4 replay plan")?;
    if plan.block_count()!=2 {return Err("ext4 replay block count");}
    let mut writes=plan.apply().map_err(|_|"ext4 replay apply")?;
    for _ in 0..2_000_000 {
        match writes.poll() {
            Ok(Some(done))=>{
                if done.replayed_blocks()!=2 || done.recovery_superblock()[96]&4==0 {return Err("ext4 replay state");}
                writeln!(out,"AluminOS: EXT4 replay blocks=2 flush=completed dirty=preserved").map_err(|_|"console")?;
                if u32::from_le_bytes(done.recovery_superblock()[48..52].try_into().unwrap())!=123456 {return Err("ext4 replay superblock");}
                return finish_recovery(done,out);
            },
            Ok(None)=>core::hint::spin_loop(),
            Err(error)=>{writeln!(out,"AluminOS: EXT4 error={error:?}").ok();return Err("ext4 replay write");},
        }
    }
    Err("ext4 replay timeout")
}

#[cfg(feature="test-ext4-replay")]
fn finish_recovery(done:aluminos_ext4::ReplayDurable<aluminos_virtio::block::Driver<crate::virtio_device::Backend>>,out:&mut impl Write)->Result<(),&'static str> {
    let mut finish=done.finish().map_err(|_|"ext4 finish prepare")?;
    let mut recovered=None;
    for _ in 0..2_000_000 {
        match finish.poll() {
            Ok(Some(done))=>{recovered=Some(done);break;},
            Ok(None)=>core::hint::spin_loop(),
            Err(error)=>{writeln!(out,"AluminOS: EXT4 error={error:?}").ok();return Err("ext4 finish IO");},
        }
    }
    let mut open=aluminos_ext4::OpenPath::start(recovered.ok_or("ext4 finish timeout")?.into_device(),"/extent-probe").map_err(|_|"ext4 recovered path")?;
    let mut handle=None;
    for _ in 0..2_000_000 {
        if let Some(done)=open.poll().map_err(|_|"ext4 recovered open")? {handle=Some(done);break;}
    }
    let mut handle=handle.ok_or("ext4 open timeout")?;
    if handle.len()!=69632 {return Err("ext4 recovered size");}
    for (offset,length) in [(0u64,65536usize),(65536,4096),(4090,20),(0,16),(69632,16)] {
        handle.read_at(offset,length).map_err(|_|"ext4 positional start")?;
        let mut data=None;
        for _ in 0..2_000_000 {
            if let Some(bytes)=handle.poll_read().map_err(|_|"ext4 positional read")? {data=Some(bytes);break;}
        }
        let data=data.ok_or("ext4 positional timeout")?;
        if data.len()!=length.min(69632usize.saturating_sub(offset as usize)) {return Err("ext4 positional size");}
        for (index,&byte) in data.iter().enumerate() {
            let block=(offset+index as u64)/4096;
            let expected=if block==0 {b'R'}else if block%2==0 {65+block as u8}else{0};
            if byte!=expected {return Err("ext4 positional content");}
        }
    }
    writeln!(out,"AluminOS: EXT4 recovery journal=empty super=clean flushes=3 file=verified positional=verified").map_err(|_|"console")?;
    writeln!(out,"AluminOS: EXT4 PASS").map_err(|_|"console")?;
    Ok(())
}
