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
    let mut mount=aluminos_ext4::ReadMount::start(recovered.ok_or("ext4 finish timeout")?.into_device()).map_err(|_|"ext4 mount start")?;
    let mut session=None;
    for _ in 0..2_000_000 {
        if let Some(done)=mount.poll().map_err(|_|"ext4 mount")? {session=Some(done);break;}
    }
    let mut session=session.ok_or("ext4 mount timeout")?;
    session.open_path("/extent-probe").map_err(|_|"ext4 open path")?;
    let mut first=None;
    for _ in 0..2_000_000 {
        if let Some(event)=session.poll().map_err(|_|"ext4 open first")? {
            let aluminos_ext4::SessionEvent::Opened(id)=event else {return Err("ext4 open event");};
            first=Some(id);break;
        }
    }
    let first=first.ok_or("ext4 first timeout")?;
    if session.len(first).map_err(|_|"ext4 first metadata")?!=69632 {return Err("ext4 recovered size");}
    for (offset,length) in [(0u64,65536usize),(65536,4096),(4090,20),(0,16),(69632,16)] {
        session.read_at(first,offset,length).map_err(|_|"ext4 positional start")?;
        let mut data=None;
        for _ in 0..2_000_000 {
            if let Some(event)=session.poll().map_err(|_|"ext4 positional read")? {
                let aluminos_ext4::SessionEvent::Read(bytes)=event else {return Err("ext4 read event");};
                data=Some(bytes);break;
            }
        }
        let data=data.ok_or("ext4 positional timeout")?;
        if data.len()!=length.min(69632usize.saturating_sub(offset as usize)) {return Err("ext4 positional size");}
        for (index,&byte) in data.iter().enumerate() {
            let block=(offset+index as u64)/4096;
            let expected=if block==0 {b'R'}else if block%2==0 {65+block as u8}else{0};
            if byte!=expected {return Err("ext4 positional content");}
        }
    }
    session.open_path("/lost+found/nested").map_err(|_|"ext4 second path")?;
    let mut second=None;
    for _ in 0..2_000_000 {
        if let Some(event)=session.poll().map_err(|_|"ext4 second open")? {
            let aluminos_ext4::SessionEvent::Opened(id)=event else {return Err("ext4 open event");};
            second=Some(id);break;
        }
    }
    let second=second.ok_or("ext4 second timeout")?;
    for (id,expected) in [(first,b'R'),(second,b'A'),(first,b'R'),(second,b'A')] {
        session.read_at(id,0,16).map_err(|_|"ext4 session read")?;
        let mut done=false;
        for _ in 0..2_000_000 {
            if let Some(event)=session.poll().map_err(|_|"ext4 session poll")? {
                let aluminos_ext4::SessionEvent::Read(bytes)=event else {return Err("ext4 read event");};
                if bytes.len()!=16||bytes.iter().any(|&b|b!=expected){return Err("ext4 handle isolation");}
                done=true;break;
            }
        }
        if !done {return Err("ext4 session timeout");}
    }
    session.close(first).map_err(|_|"ext4 close first")?;
    session.close(second).map_err(|_|"ext4 close second")?;
    let device=session.release().map_err(|_|"ext4 release")?;
    writeln!(out,"AluminOS: EXT4 recovery journal=empty super=clean flushes=3 file=verified positional=verified handles=2 mount=verified paths=verified").map_err(|_|"console")?;
    overwrite_file(device,out)?;
    writeln!(out,"AluminOS: EXT4 PASS").map_err(|_|"console")?;
    Ok(())
}

#[cfg(feature="test-ext4-replay")]
fn overwrite_file(device:aluminos_virtio::block::Driver<crate::virtio_device::Backend>,out:&mut impl Write)->Result<(),&'static str> {
    let mut open=aluminos_ext4::OpenPath::start(device,"/extent-probe").map_err(|_|"overwrite open start")?;
    let mut file=None;
    for _ in 0..2_000_000 {if let Some(done)=open.poll().map_err(|_|"overwrite open")?{file=Some(done);break;}}
    let mut write=file.ok_or("overwrite open timeout")?.overwrite_at(113,&[b'X';2711],123456789,987654321).map_err(|_|"overwrite start")?;
    let mut committed=None;
    for _ in 0..2_000_000 {
        match write.poll() {
            Ok(Some(done))=>{committed=Some(done);break;},Ok(None)=>core::hint::spin_loop(),
            Err(error)=>{writeln!(out,"AluminOS: EXT4 overwrite error={error:?}").ok();return Err("overwrite commit");},
        }
    }
    let mut checkpoint=committed.ok_or("overwrite commit timeout")?.checkpoint().map_err(|_|"overwrite checkpoint start")?;
    let mut durable=None;
    for _ in 0..2_000_000 {if let Some(done)=checkpoint.poll().map_err(|_|"overwrite checkpoint")?{durable=Some(done);break;}}
    let mut finish=durable.ok_or("overwrite checkpoint timeout")?.finish().map_err(|_|"overwrite finish start")?;
    let mut recovered=None;
    for _ in 0..2_000_000 {if let Some(done)=finish.poll().map_err(|_|"overwrite finish")?{recovered=Some(done);break;}}
    let mut open=aluminos_ext4::OpenPath::start(recovered.ok_or("overwrite finish timeout")?.into_device(),"/extent-probe").map_err(|_|"overwrite reopen start")?;
    let mut file=None;
    for _ in 0..2_000_000 {if let Some(done)=open.poll().map_err(|_|"overwrite reopen")?{file=Some(done);break;}}
    let mut file=file.ok_or("overwrite reopen timeout")?;
    for offset in [0u64,65536] {
        file.read_at(offset,65536).map_err(|_|"overwrite reread start")?;
        let mut bytes=None;
        for _ in 0..2_000_000 {if let Some(done)=file.poll_read().map_err(|_|"overwrite reread")?{bytes=Some(done);break;}}
        let bytes=bytes.ok_or("overwrite reread timeout")?;
        if bytes.len()!=(69632-offset as usize).min(65536){return Err("overwrite reread size");}
        for (index,&b) in bytes.iter().enumerate() {
            let position=offset+index as u64;let block=position/4096;
            let expected=if (113..2824).contains(&position){b'X'}else if block==0{b'R'}else if block%2==0{65+block as u8}else{0};
            if b!=expected{return Err("overwrite reread content");}
        }
    }
    writeln!(out,"AluminOS: EXT4 overwrite offset=113 bytes=2711 data=journaled inode=journaled checkpoint=verified").map_err(|_|"console")?;
    let mut append=file.append(&[b'Z';4096],123456789,987654321).map_err(|_|"append start")?;
    let mut committed=None;
    for _ in 0..2_000_000 {
        match append.poll() {
            Ok(Some(done))=>{committed=Some(done);break;},Ok(None)=>core::hint::spin_loop(),
            Err(error)=>{writeln!(out,"AluminOS: EXT4 append error={error:?}").ok();return Err("append commit");},
        }
    }
    let mut checkpoint=committed.ok_or("append commit timeout")?.checkpoint().map_err(|_|"append checkpoint start")?;
    let mut durable=None;
    for _ in 0..2_000_000 {if let Some(done)=checkpoint.poll().map_err(|_|"append checkpoint")?{durable=Some(done);break;}}
    let mut finish=durable.ok_or("append checkpoint timeout")?.finish().map_err(|_|"append finish start")?;
    let mut recovered=None;
    for _ in 0..2_000_000 {if let Some(done)=finish.poll().map_err(|_|"append finish")?{recovered=Some(done);break;}}
    let mut open=aluminos_ext4::OpenPath::start(recovered.ok_or("append finish timeout")?.into_device(),"/extent-probe").map_err(|_|"append reopen start")?;
    let mut file=None;
    for _ in 0..2_000_000 {if let Some(done)=open.poll().map_err(|_|"append reopen")?{file=Some(done);break;}}
    let mut file=file.ok_or("append reopen timeout")?;
    if file.len()!=73728{return Err("append size");}
    for offset in [0u64,65536] {
        file.read_at(offset,65536).map_err(|_|"append reread start")?;
        let mut bytes=None;
        for _ in 0..2_000_000 {if let Some(done)=file.poll_read().map_err(|_|"append reread")?{bytes=Some(done);break;}}
        let bytes=bytes.ok_or("append reread timeout")?;
        if bytes.len()!=(73728-offset as usize).min(65536){return Err("append reread size");}
        for (index,&b) in bytes.iter().enumerate() {
            let position=offset+index as u64;let block=position/4096;
            let expected=if block==17{b'Z'}else if (113..2824).contains(&position){b'X'}else if block==0{b'R'}else if block%2==0{65+block as u8}else{0};
            if b!=expected{return Err("append reread content");}
        }
    }
    writeln!(out,"AluminOS: EXT4 append bytes=4096 size=73728 allocation=journaled checkpoint=verified").map_err(|_|"console")?;
    Ok(())
}
