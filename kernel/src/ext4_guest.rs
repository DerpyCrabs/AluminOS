//! Qualification only: disposable fixture, real native DMA and Linux metadata code.
use aluminos_block::BlockDevice;
use aluminos_ext4::{FileEvent, InspectPath};
use core::fmt::Write;
pub fn read(d: aluminos_virtio::block::Driver<crate::virtio_device::Backend>, out: &mut impl Write) -> Result<(), &'static str> {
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

pub fn replay(d: aluminos_virtio::block::Driver<crate::virtio_device::Backend>, out: &mut impl Write) -> Result<(), &'static str> {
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
            let aluminos_ext4::SessionEvent::Opened(id,_)=event else {return Err("ext4 open event");};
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
            let aluminos_ext4::SessionEvent::Opened(id,_)=event else {return Err("ext4 open event");};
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

fn overwrite_file(device:aluminos_virtio::block::Driver<crate::virtio_device::Backend>,out:&mut impl Write)->Result<(),&'static str> {
    let mut open=aluminos_ext4::OpenPath::start(device,"/extent-probe").map_err(|_|"overwrite open start")?;
    let mut file=None;
    for _ in 0..2_000_000 {if let Some(done)=open.poll().map_err(|_|"overwrite open")?{file=Some(done);break;}}
    let (session,first)=aluminos_ext4::ReadSession::from_handle(file.ok_or("overwrite open timeout")?).map_err(|_|"session adopt")?;
    let mut session=session.into_writable().map_err(|_|"session writable")?;
    session.open_inode(12).map_err(|_|"session alias start")?;
    let aluminos_ext4::SessionEvent::Opened(second,_)=write_session_event(&mut session)? else {return Err("session alias event");};
    session.overwrite_at(first,113,&[b'X';2711],123456789,987654321).map_err(|_|"overwrite start")?;
    match write_session_event(&mut session)? {
        aluminos_ext4::SessionEvent::Written{file,bytes,..} if file==first&&bytes==2711=>{},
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
        aluminos_ext4::SessionEvent::Written{file,bytes,..} if file==second&&bytes==4096=>{},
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
    let aluminos_ext4::SessionEvent::Opened(directory,_)=write_session_event(&mut session)? else {return Err("session directory event");};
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
    let aluminos_ext4::SessionEvent::Opened(b,_)=write_session_event(&mut session)? else{return Err("orphan b event")};
    session.open_inode(15).map_err(|_|"orphan alias open")?;
    let aluminos_ext4::SessionEvent::Opened(alias,_)=write_session_event(&mut session)? else{return Err("orphan alias event")};
    session.open_directory("/").map_err(|_|"orphan root open")?;
    let aluminos_ext4::SessionEvent::Opened(root,_)=write_session_event(&mut session)? else{return Err("orphan root event")};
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

fn write_session_event<D:BlockDevice>(session:&mut aluminos_ext4::WriteSession<D>)->Result<aluminos_ext4::SessionEvent,&'static str> {
    for _ in 0..2_000_000 {if let Some(event)=session.poll().map_err(|_|"write session poll")?{return Ok(event);}core::hint::spin_loop();}
    Err("write session timeout")
}

fn mount_namespace<D:BlockDevice>(device:D)->Result<aluminos_ext4::WriteSession<D>,&'static str>{
    let mut mount=aluminos_ext4::ReadMount::start(device).map_err(|_|"namespace mount start")?;
    for _ in 0..2_000_000{
        if let Some(session)=mount.poll().map_err(|_|"namespace mount poll")?{
            return session.into_writable().map_err(|_|"namespace mount writable");
        }
    }
    Err("namespace mount timeout")
}

pub fn namespace(device:aluminos_virtio::block::Driver<crate::virtio_device::Backend>,host:&'static crate::acpi_host::BootstrapHost,frames:&'static crate::frame_owner::Frames,out:&mut impl Write)->Result<(),&'static str>{
    use aluminos_ext4::{SessionEvent,CreateOptions,Error};
    use aluminos_acpi::host::Host;
    // Separate fixture GPT generated by toolchains/boot/image.py::tables
    // using the "ext4-namespace" identity. The deployment root is independent.
    let id = [0xad, 0x7e, 0xf2, 0x54, 0x41, 0xa1, 0xca, 0x5f, 0xaf, 0x5, 0xb3, 0xe1, 0x6a, 0x40, 0x18, 0xfb];
    let device=crate::boot_root::open_partition(device,id,||host.now_ns(),||Ok(()))?;
    writeln!(out,"AluminOS: GPT root identity=verified copies=consistent scope=partition").map_err(|_|"console")?;
    if device.geometry().sectors!=128*1024*1024/512||device.geometry().read_only{return Err("namespace geometry")}
    let mut session=mount_namespace(device)?;
    session.open_directory("/").map_err(|_|"namespace root")?;let SessionEvent::Opened(root,_)=write_session_event(&mut session)?else{return Err("namespace root event")};
    let mut operation=0u32;
    let mut event=|session:&mut aluminos_ext4::WriteSession<aluminos_block::partition::Partition<aluminos_virtio::block::Driver<crate::virtio_device::Backend>>>|->Result<SessionEvent,&'static str>{operation+=1;for _ in 0..2_000_000{match session.poll(){Ok(Some(done))=>return Ok(done),Ok(None)=>core::hint::spin_loop(),Err(error)=>{writeln!(out,"AluminOS: EXT4 namespace operation={operation} error={error:?}").ok();return Err("namespace operation failed")}}}Err("namespace operation timeout")};
    session.read_directory(root,None).map_err(|_|"boot root listing")?;
    let SessionEvent::Directory{entries,next,..}=event(&mut session)?else{return Err("boot root listing event")};
    if next.is_some(){return Err("unexpected boot root pagination")}
    let persisted=entries.iter().any(|entry|entry.name==b"native");
    let data:[u8;4096]=core::array::from_fn(|i|((i*17+3)%251) as u8);
    let mut options=CreateOptions{mode:0x41ed,uid:1000,gid:1000,generation:1,seconds:123456789,nanoseconds:0};
    let (native,staging,file)=if persisted {
        session.open_directory("/native").map_err(|_|"persisted native")?;
        let SessionEvent::Opened(native,_)=event(&mut session)?else{return Err("persisted native event")};
        session.open_directory("/native/renamed").map_err(|_|"persisted renamed")?;
        let SessionEvent::Opened(staging,_)=event(&mut session)?else{return Err("persisted renamed event")};
        session.open_path("/native/soft").map_err(|_|"persisted payload")?;
        let SessionEvent::Opened(file,_)=event(&mut session)?else{return Err("persisted payload event")};
        (native,staging,file)
    }else{
    session.create(root,"native",options).map_err(|_|"namespace mkdir")?;if !matches!(event(&mut session)?,SessionEvent::Created{..}){return Err("namespace mkdir event")}
    session.open_directory("/native").map_err(|_|"namespace native open")?;let SessionEvent::Opened(native,_)=event(&mut session)?else{return Err("namespace native event")};
    options.generation=2;session.create(root,"staging",options).map_err(|_|"namespace staging mkdir")?;if !matches!(event(&mut session)?,SessionEvent::Created{..}){return Err("namespace staging event")}
    session.open_directory("/staging").map_err(|_|"namespace staging open")?;let SessionEvent::Opened(staging,_)=event(&mut session)?else{return Err("namespace staging open event")};
    options.mode=0x81a4;options.generation=3;session.create(staging,"payload",options).map_err(|_|"namespace create")?;if !matches!(event(&mut session)?,SessionEvent::Created{..}){return Err("namespace create event")}
    session.open_path("/staging/payload").map_err(|_|"namespace payload open")?;let SessionEvent::Opened(file,_)=event(&mut session)?else{return Err("namespace payload event")};
    session.append(file,&data,123456789,0).map_err(|_|"namespace append")?;if !matches!(event(&mut session)?,SessionEvent::Written{bytes:4096,..}){return Err("namespace append event")}
    session.rename_to_noreplace(root,"staging",native,"renamed",123456789,0).map_err(|_|"namespace move")?;if !matches!(event(&mut session)?,SessionEvent::Renamed{..}){return Err("namespace move event")}
    session.rename_to_noreplace(root,"native",staging,"cycle",123456789,0).map_err(|_|"namespace cycle start")?;let mut rejected=false;
    for _ in 0..2_000_000{match session.poll(){Ok(None)=>{},Err(Error::Unsupported)=>{rejected=true;break},_=>return Err("namespace cycle outcome")}}if !rejected{return Err("namespace cycle timeout")}
    session.link(staging,"payload",native,"hard",123456789,0).map_err(|_|"namespace link")?;if !matches!(event(&mut session)?,SessionEvent::Linked{..}){return Err("namespace link event")}
    options.generation=4;session.symlink(native,"soft",b"renamed/payload",options).map_err(|_|"namespace symlink")?;if !matches!(event(&mut session)?,SessionEvent::Created{..}){return Err("namespace symlink event")}
    options.mode=0x41ed;options.generation=5;session.create(native,"temporary",options).map_err(|_|"namespace temporary")?;if !matches!(event(&mut session)?,SessionEvent::Created{..}){return Err("namespace temporary event")}
    session.rmdir(native,"temporary",123456789,0).map_err(|_|"namespace rmdir")?;if !matches!(event(&mut session)?,SessionEvent::Unlinked{..}){return Err("namespace rmdir event")}
        (native,staging,file)
    };
    session.read_at(file,0,4096).map_err(|_|"namespace retained read")?;if !matches!(event(&mut session)?,SessionEvent::Read(bytes) if bytes==data){return Err("namespace retained content")}
    session.path_metadata("/native/soft",false).map_err(|_|"namespace lstat")?;
    if !matches!(event(&mut session)?,SessionEvent::Metadata(stat) if stat.mode&0xf000==0xa000&&stat.size==15){return Err("namespace lstat values")}
    session.path_metadata("/native/soft",true).map_err(|_|"namespace path stat")?;
    if !matches!(event(&mut session)?,SessionEvent::Metadata(stat) if stat==session.metadata(file).map_err(|_|"namespace stat alias")?){return Err("namespace path stat values")}
    let stat=session.metadata(file).map_err(|_|"namespace stat")?;
    if stat.size!=4096||stat.sectors!=8||stat.links!=2||stat.uid!=1000||stat.gid!=1000||stat.generation!=3||stat.mode!=0x81a4||stat.modified.seconds!=123456789{return Err("namespace stat values")}
    session.read_directory(native,None).map_err(|_|"namespace listing")?;
    let SessionEvent::Directory{file:listed,entries,next}=event(&mut session)?else{return Err("namespace listing event")};
    if listed!=native||next.is_some()||entries.len()!=5{return Err("namespace listing size")}
    for name in [b".".as_slice(),b"..",b"renamed",b"hard",b"soft"]{if entries.iter().filter(|e|e.name==name).count()!=1{return Err("namespace listing names")}}
    session.fsync(native).map_err(|_|"namespace fsync")?;if !matches!(event(&mut session)?,SessionEvent::Synced(id) if id==native){return Err("namespace fsync event")}
    options.mode=0x41ed;options.generation=6;
    session.create(root,"pages",options).map_err(|_|"snapshot mkdir")?;if !matches!(event(&mut session)?,SessionEvent::Created{..}){return Err("snapshot mkdir event")}
    session.open_directory("/pages").map_err(|_|"snapshot open")?;let SessionEvent::Opened(pages,_)=event(&mut session)?else{return Err("snapshot open event")};
    options.mode=0x81a4;
    for index in 0..35u8 {let name=[b'f',b'0'+index/10,b'0'+index%10];let name=core::str::from_utf8(&name).map_err(|_|"snapshot name")?;
        session.create(pages,name,options).map_err(|_|"snapshot create")?;if !matches!(event(&mut session)?,SessionEvent::Created{..}){return Err("snapshot create event")}}
    session.close(pages).map_err(|_|"snapshot close")?;
    for id in [file,staging,native,root]{session.close(id).map_err(|_|"namespace close")?;}
    let device=session.release().map_err(|_|"namespace release")?;
    let session=mount_namespace(device)?;
    let owner=aluminos_ext4::owner::Owner::new(session).map_err(|_|"owner start")?;
    let owner=crate::ext4_runtime::qualify(owner,host,frames,out)?;
    let session=crate::ext4_parallel_guest::qualify(owner.into_session().map_err(|_|"parallel admission")?)?;
    let owner=aluminos_ext4::owner::Owner::new(session).map_err(|_|"parallel returned owner")?;
    writeln!(out,"AluminOS: EXT4 parallel reads=4 payloads=verified close-barrier=verified").map_err(|_|"console")?;
    use aluminos_ext4::owner::Request;
    let mut mailbox=aluminos_ext4::mailbox::Mailbox::new().map_err(|_|"mailbox start")?;
    let mut worker=aluminos_ext4::mailbox::Worker::new(owner).map_err(|_|"worker start")?;
    let ticket=mailbox.submit(Request::Open{path:alloc::string::String::from("/native/soft"),kind:aluminos_ext4::OpenKind::Any,follow:true}).map_err(|_|"mailbox open submit")?;
    worker.accept(mailbox.dispatch().ok_or("mailbox open dispatch")?).map_err(|_|"mailbox open accept")?;
    let mut opened=None;
    for _ in 0..2_000_000{
        if let Some(reply)=worker.poll(){
            if mailbox.publish(reply).map_err(|_|"mailbox open publish")?!=ticket{return Err("mailbox open identity")}
            let result=mailbox.take(ticket).map_err(|_|"mailbox open take")?.ok_or("mailbox open pending")?.map_err(|_|"mailbox open failed")?;
            let SessionEvent::Opened(id,_)=result else{return Err("mailbox open event")};opened=Some(id);break;
        }
    }
    let id=opened.ok_or("mailbox open timeout")?;
    let mut ids=alloc::vec::Vec::new();
    for request in [Request::Read{file:id,offset:0,length:64},Request::Metadata(id),Request::Sync{file:id,data_only:false},Request::Close(id)]{ids.push(mailbox.submit(request).map_err(|_|"owner submit")?);}
    while let Some(submission)=mailbox.dispatch(){worker.accept(submission).map_err(|_|"worker capacity")?;}
    // Metadata can finish while a read lane waits on the device. Match
    // replies by ticket, but still enforce the same-inode sync/close barriers.
    let mut completed = [false; 4];
    for _ in 0..2_000_000 {
        let Some(reply) = worker.poll() else { continue };
        let ticket = mailbox.publish(reply).map_err(|_| "mailbox publish")?;
        let index = ids.iter().position(|&id| id == ticket).ok_or("owner unknown ticket")?;
        if completed[index] { return Err("owner duplicate ticket"); }
        let result = mailbox.take(ticket).map_err(|_| "mailbox ticket")?
            .ok_or("mailbox pending")?.map_err(|_| "owner request")?;
        match (index, result) {
            (0, SessionEvent::Read(bytes)) if bytes == data[..64] => {}
            (1, SessionEvent::Metadata(stat)) if stat.size == 4096 && stat.links == 2 => {}
            (2, SessionEvent::Synced(file)) if file == id && completed[0] && completed[1] => {}
            (3, SessionEvent::Closed(file)) if file == id && completed[2] => {}
            _ => return Err("owner completion or barrier"),
        }
        completed[index] = true;
        if completed[3] { break; }
    }
    if !completed[3] { return Err("owner timeout"); }
    let mut session=worker.into_owner().map_err(|_|"worker outstanding")?.into_session().map_err(|_|"owner outstanding")?;
    session.open_directory("/pages").map_err(|_|"snapshot cleanup open")?;let SessionEvent::Opened(pages,_)=write_session_event(&mut session)?else{return Err("snapshot cleanup event")};
    for index in 0..35u8 {let name=[b'f',b'0'+index/10,b'0'+index%10];let name=core::str::from_utf8(&name).map_err(|_|"snapshot cleanup name")?;
        session.unlink(pages,name,123456789,0).map_err(|_|"snapshot cleanup unlink")?;if !matches!(write_session_event(&mut session)?,SessionEvent::Unlinked{..}){return Err("snapshot unlink event")}}
    session.close(pages).map_err(|_|"snapshot cleanup close")?;
    session.open_directory("/").map_err(|_|"snapshot cleanup root")?;let SessionEvent::Opened(root,_)=write_session_event(&mut session)?else{return Err("snapshot root event")};
    session.rmdir(root,"pages",123456789,0).map_err(|_|"snapshot cleanup rmdir")?;if !matches!(write_session_event(&mut session)?,SessionEvent::Unlinked{..}){return Err("snapshot rmdir event")}
    session.close(root).map_err(|_|"snapshot root close")?;
    let mut device=session.release().map_err(|_|"owner release")?;
    // Fresh admission after owner/task teardown must use persisted metadata and
    // data, not the old session's inode/cache or descriptor identities.
    for _ in 0..3{
        let mut mounted=mount_namespace(device)?;
        if mounted.metadata(id)!=Err(Error::State){return Err("remount accepted stale descriptor")}
        mounted.open_path("/native/soft").map_err(|_|"remount open")?;
        let SessionEvent::Opened(reopened,_)=write_session_event(&mut mounted)?else{return Err("remount open event")};
        let stat=mounted.metadata(reopened).map_err(|_|"remount stat")?;
        if stat.size!=4096||stat.links!=2{return Err("remount metadata")}
        mounted.read_at(reopened,0,4096).map_err(|_|"remount read")?;
        if !matches!(write_session_event(&mut mounted)?,SessionEvent::Read(bytes) if bytes==data){return Err("remount content")}
        mounted.close(reopened).map_err(|_|"remount close")?;
        device=mounted.release().map_err(|_|"remount release")?;
    }
    drop(device);
    if persisted {writeln!(out,"AluminOS: EXT4 persistence reboot=verified contents=verified metadata=verified links=verified owner=verified reopen=verified").map_err(|_|"console")?;} else {
    writeln!(out,"AluminOS: EXT4 namespace create=verified move=verified links=verified rmdir=verified cycles=rejected listing=verified stat=verified lstat=verified owner=barriers mailbox=verified task-wait=verified client-api=verified client-directory=verified client-relative=verified client-stat=verified native-stat=verified native-file=verified native-append=verified native-directory=verified nofollow=verified open-kind=verified native-namespace=verified libc-descriptors=verified deferred-close=verified reopen=verified").map_err(|_|"console")?;
    }
    writeln!(out,"AluminOS: EXT4 PASS").map_err(|_|"console")?;Ok(())
}
