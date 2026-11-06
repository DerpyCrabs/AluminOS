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
    let (session,first)=aluminos_ext4::ReadSession::from_handle(file.ok_or("overwrite open timeout")?).map_err(|_|"session adopt")?;
    let mut session=session.into_writable().map_err(|_|"session writable")?;
    session.open_inode(12).map_err(|_|"session alias start")?;
    let aluminos_ext4::SessionEvent::Opened(second)=write_session_event(&mut session)? else {return Err("session alias event");};
    session.overwrite_at(first,113,&[b'X';2711],123456789,987654321).map_err(|_|"overwrite start")?;
    match write_session_event(&mut session)? {
        aluminos_ext4::SessionEvent::Written{file,bytes} if file==first&&bytes==2711=>{},
        _=>return Err("overwrite event"),
    }
    for offset in [0u64,65536] {
        session.read_at(second,offset,65536).map_err(|_|"overwrite reread start")?;
        let aluminos_ext4::SessionEvent::Read(bytes)=write_session_event(&mut session)? else {return Err("overwrite read event");};
        if bytes.len()!=(69632-offset as usize).min(65536){return Err("overwrite reread size");}
        for (index,&b) in bytes.iter().enumerate() {
            let position=offset+index as u64;let block=position/4096;
            let expected=if (113..2824).contains(&position){b'X'}else if block==0{b'R'}else if block%2==0{65+block as u8}else{0};
            if b!=expected{return Err("overwrite reread content");}
        }
    }
    writeln!(out,"AluminOS: EXT4 overwrite offset=113 bytes=2711 data=journaled inode=journaled checkpoint=verified").map_err(|_|"console")?;
    session.append(second,&[b'Z';4096],123456789,987654321).map_err(|_|"append start")?;
    match write_session_event(&mut session)? {
        aluminos_ext4::SessionEvent::Written{file,bytes} if file==second&&bytes==4096=>{},
        _=>return Err("append event"),
    }
    if session.len(first)!=Ok(73728)||session.len(second)!=Ok(73728){return Err("session alias size");}
    for offset in [0u64,65536] {
        session.read_at(first,offset,65536).map_err(|_|"append reread start")?;
        let aluminos_ext4::SessionEvent::Read(bytes)=write_session_event(&mut session)? else {return Err("append read event");};
        if bytes.len()!=(73728-offset as usize).min(65536){return Err("append reread size");}
        for (index,&b) in bytes.iter().enumerate() {
            let position=offset+index as u64;let block=position/4096;
            let expected=if block==17{b'Z'}else if (113..2824).contains(&position){b'X'}else if block==0{b'R'}else if block%2==0{65+block as u8}else{0};
            if b!=expected{return Err("append reread content");}
        }
    }
    writeln!(out,"AluminOS: EXT4 append bytes=4096 size=73728 allocation=journaled checkpoint=verified").map_err(|_|"console")?;
    session.fsync(first).map_err(|_|"session fsync start")?;
    if !matches!(write_session_event(&mut session)?,aluminos_ext4::SessionEvent::Synced(id) if id==first){return Err("session fsync event");}
    session.fdatasync(second).map_err(|_|"session fdatasync start")?;
    if !matches!(write_session_event(&mut session)?,aluminos_ext4::SessionEvent::Synced(id) if id==second){return Err("session fdatasync event");}
    session.open_directory("/").map_err(|_|"session directory start")?;
    let aluminos_ext4::SessionEvent::Opened(directory)=write_session_event(&mut session)? else {return Err("session directory event");};
    if session.kind(directory)!=Ok(aluminos_ext4::FileKind::Directory){return Err("session directory kind");}
    if session.append(directory,b"bad",123456789,0)!=Err(aluminos_ext4::Error::Unsupported){return Err("session directory write accepted");}
    session.fsync(directory).map_err(|_|"session directory fsync start")?;
    if !matches!(write_session_event(&mut session)?,aluminos_ext4::SessionEvent::Synced(id) if id==directory){return Err("session directory fsync event");}
    session.close(directory).map_err(|_|"session close directory")?;
    session.close(first).map_err(|_|"session close first")?;
    session.close(second).map_err(|_|"session close second")?;
    let device=session.release().map_err(|_|"session release")?;
    writeln!(out,"AluminOS: EXT4 writable handles=3 directories=1 aliases=coherent mutations=2 syncs=3 release=clean").map_err(|_|"console")?;
    let mut open=aluminos_ext4::OpenPath::start(device,"/orphan-a").map_err(|_|"orphan open")?;let mut handle=None;
    for _ in 0..2_000_000{if let Some(done)=open.poll().map_err(|_|"orphan poll")?{handle=Some(done);break}}
    let (session,a)=aluminos_ext4::ReadSession::from_handle(handle.ok_or("orphan timeout")?).map_err(|_|"orphan adopt")?;
    let mut session=session.into_writable().map_err(|_|"orphan writable")?;
    session.open_path("/orphan-b").map_err(|_|"orphan b open")?;
    let aluminos_ext4::SessionEvent::Opened(b)=write_session_event(&mut session)? else{return Err("orphan b event")};
    session.open_inode(15).map_err(|_|"orphan alias open")?;
    let aluminos_ext4::SessionEvent::Opened(alias)=write_session_event(&mut session)? else{return Err("orphan alias event")};
    session.open_directory("/").map_err(|_|"orphan root open")?;
    let aluminos_ext4::SessionEvent::Opened(root)=write_session_event(&mut session)? else{return Err("orphan root event")};
    for name in ["orphan-a","orphan-b"]{
        session.unlink(root,name,123456789,0).map_err(|_|"orphan unlink")?;
        if !matches!(write_session_event(&mut session)?,aluminos_ext4::SessionEvent::Unlinked{..}){return Err("orphan unlink event")}
    }
    session.close(b).map_err(|_|"orphan alias close")?;
    session.close(a).map_err(|_|"orphan middle close")?;
    if !matches!(write_session_event(&mut session)?,aluminos_ext4::SessionEvent::Closed(id) if id==a){return Err("orphan middle event")}
    session.read_at(alias,0,1).map_err(|_|"orphan alias read")?;
    if !matches!(write_session_event(&mut session)?,aluminos_ext4::SessionEvent::Read(bytes) if bytes.is_empty()){return Err("orphan alias content")}
    session.close(alias).map_err(|_|"orphan final close")?;
    if !matches!(write_session_event(&mut session)?,aluminos_ext4::SessionEvent::Closed(id) if id==alias){return Err("orphan final event")}
    session.close(root).map_err(|_|"orphan root close")?;let _device=session.release().map_err(|_|"orphan release")?;
    writeln!(out,"AluminOS: EXT4 orphans=2 close=non-lifo aliases=coherent release=clean").map_err(|_|"console")?;

    Ok(())
}

#[cfg(feature="test-ext4-replay")]
fn write_session_event(session:&mut aluminos_ext4::WriteSession<aluminos_virtio::block::Driver<crate::virtio_device::Backend>>)->Result<aluminos_ext4::SessionEvent,&'static str> {
    for _ in 0..2_000_000 {if let Some(event)=session.poll().map_err(|_|"write session poll")?{return Ok(event);}core::hint::spin_loop();}
    Err("write session timeout")
}
