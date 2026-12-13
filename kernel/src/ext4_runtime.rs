//! Native task qualification for the ext4 request transport. Clients park while
//! the device owner advances I/O; no mailbox guard survives a switch or disk poll.
use crate::{acpi_host::BootstrapHost, frame_owner::Frames, thread_runtime::{ClockIrq, PageStack, ProbeTls}};
use alloc::{boxed::Box, vec::Vec};
use aluminos_acpi::host::Host;
use crate::ext4_channel::{Channel, Mask};
use aluminos_block::BlockDevice;
use aluminos_ext4::{Error, owner::Owner};
use aluminos_scheduler::{Exit, RunResult, Scheduler, Task, Thread};
use core::cell::Cell;

/// Runs on the primary SMP home. Remote clients share only the channel;
/// the device and local test state remain on CPU0. All clients join before return.
pub fn qualify<D: BlockDevice + crate::ext4_service::DiagDeviceStats + 'static>(owner: Owner<D>, host: &'static BootstrapHost, frames: &'static Frames, out:&mut impl core::fmt::Write) -> Result<Owner<D>, &'static str> {
    if !crate::component_runtime::native_threads_allowed() { return Err("ext4 task panic boundary") }
    let setup = Mask::new(host);
    let service:&'static crate::ext4_service::Service<'static,D>; // Outlives scheduler captures, including early-return cleanup.
    let done:&'static Cell<usize>=Box::leak(Box::new(Cell::new(0)));
    let operations:&'static Cell<usize>=Box::leak(Box::new(Cell::new(0)));
    let failure:&'static Cell<Option<&'static str>>=Box::leak(Box::new(Cell::new(None)));
    let owner_stack = Box::new(PageStack::allocate(frames, 64).map_err(|_| "ext4 owner stack")?);
    let owner_tls = Box::new(ProbeTls::allocate(frames, 1).map_err(|_| "ext4 owner tls")?);
    // The foreign scheduler is an undispatched negative-admission fixture.
    // SAFETY: authentic Host, masked construction; no switch or foreign task.
    let scheduler=crate::smp_runtime::homes().current().map_err(|_|"ext4 primary home")?;
    let foreign=unsafe{Scheduler::new(ClockIrq::new(host),1)};
    let foreign=foreign.map_err(|_|"ext4 foreign scheduler")?;
    let mut prepared=crate::ext4_service::Service::new(host,scheduler.scheduler_id(),owner).map_err(|_|"ext4 service")?;
    let access=Box::leak(Box::new(aluminos_scheduler::home::Access::Homes(crate::smp_runtime::homes())));
    prepared.share(access).map_err(|_|"ext4 SMP clients")?;
    service=Box::leak(Box::new(match prepared.into_owner(){Err(service)=>service,Ok(_)=>return Err("ext4 premature owner release")}));
    assert_eq!(service.run(&*foreign,||true),Err(Error::State));
    let channel=service.channel();
    // No foreign task is dispatched: rejection must happen before any wait,
    // queue admission, descriptor reservation or device operation.
    assert!(matches!(channel.open_owned(&*foreign,"/native/soft",false),Err(Error::State)));
    assert!(matches!(channel.call(&*foreign,aluminos_ext4::owner::Request::PathMetadata{path:alloc::string::String::from("/native/soft"),follow:true}),Err(Error::State)));
    assert_eq!(channel.seal(&*foreign),Err(Error::State));
    assert!(channel.idle());assert_eq!(channel.retirement_status(),(0,None));assert_eq!(channel.wait_counts(),(0,0));
    drop(foreign);
    let mut owner_task = scheduler.spawn(owner_stack, owner_tls, Task::new(move |thread| {
        service.run(thread,||done.get()==2).expect("ext4 service run");
        Exit(0)
    })).map_err(|_| "ext4 owner spawn")?;
    crate::ext4_smp::submit(channel,frames);
    let mut clients = Vec::new();
    for index in 0..2 {
        let client_stack = Box::new(PageStack::allocate(frames, 16).map_err(|_| "ext4 client stack")?);
        let client_tls = Box::new(ProbeTls::allocate(frames, index + 2).map_err(|_| "ext4 client tls")?);
        let (channel, done, operations, failure) = (channel, done, operations, failure);
        clients.push(scheduler.spawn(client_stack, client_tls, Task::new(move |thread| {
            while !crate::ext4_smp::completed(){thread.yield_now();}
            assert_eq!(channel.open(thread, "/native/missing", false), Err(Error::NotFound));
            assert!(matches!(channel.open_owned_options(thread, "/native/soft", false, false), Err(Error::SymlinkLoop)));
            let nofollow_dir = channel.open_owned_kind(thread, "/native", aluminos_ext4::OpenKind::Any, false).unwrap();
            assert!(matches!(nofollow_dir.open_relative_options("soft", false, false), Err(Error::SymlinkLoop)));
            let direct = nofollow_dir.open_relative_checked("hard", aluminos_ext4::OpenKind::Any, false,aluminos_ext4::OpenAccess{uid:2000,gid:2000,requested:4}).unwrap();
            let mut check = [0;2]; assert_eq!(direct.read_at(0,&mut check),Ok(2)); assert_eq!(check,[3,20]);
            drop(direct); drop(nofollow_dir);
            assert!(matches!(channel.open_owned_checked(thread,"/native/soft",aluminos_ext4::OpenKind::Regular,true,
                aluminos_ext4::OpenAccess{uid:2000,gid:2000,requested:2}),Err(Error::Denied)));
            let opened = channel.open_owned_checked(thread,"/native/soft",aluminos_ext4::OpenKind::Regular,true,
                aluminos_ext4::OpenAccess{uid:1000,gid:1000,requested:6}).expect("ext4 checked client open");
            // A live descriptor prevents unmount even when the queue is idle.
            assert_eq!(channel.seal(thread),Err(Error::State));
            let stat = opened.metadata().expect("ext4 client stat");
            assert_eq!((stat.size, stat.links), (4096, 2));
            let reported = crate::ext4_native::metadata(stat, 1, aluminos_native_services::Permissions { read: true, write: true, execute: false }).unwrap();
            let policy = aluminos_libc_native_runtime::activation::StatPolicy { volumes: &[aluminos_libc_native_runtime::activation::StorageDevice { storage: 1, device: 1 }],
                principal: aluminos_libc_native_runtime::activation::Principal { uid: u32::MAX, gid: u32::MAX },
                block_size: 4096, read_mode: 0, write_mode: 0, execute_mode: 0, diagnostic_device: 0 };
            let reported = policy.convert(reported).expect("ext4 native stat conversion");
            assert_eq!((reported.uid, reported.gid, reported.mode, reported.blocks), (stat.uid, stat.gid, u32::from(stat.mode), stat.sectors as i64));

            for length in 1..=16 {
                let mut output = [0xee; 20];
                assert_eq!(opened.read_at(0, &mut output[..length]), Ok(length));
                for (i, byte) in output[..length].iter().enumerate() { assert_eq!(*byte, ((i * 17 + 3) % 251) as u8); }
                assert!(output[length..].iter().all(|&byte| byte == 0xee));
                operations.set(operations.get() + 1);
            }
            // Disjoint ranges expose actual writes without making the clients'
            // expectations depend on scheduler order. Restore only after readback.
            let offset = 128 + index * 4;
            let changed = [0xa5, index as u8];
            assert_eq!(opened.overwrite(offset as u64, &changed, 123456789, 0), Ok(2));
            opened.sync(index == 0).expect("ext4 client sync");
            let mut observed = [0; 2];
            assert_eq!(opened.read_at(offset as u64, &mut observed), Ok(2));
            assert_eq!(observed, changed);
            let original = [((offset * 17 + 3) % 251) as u8, (((offset + 1) * 17 + 3) % 251) as u8];
            assert_eq!(opened.overwrite(offset as u64, &original, 123456789, 0), Ok(2));
            opened.sync(false).expect("ext4 client restore sync");
            assert!(matches!(opened.read_directory(None), Err(Error::Unsupported)));
            let directory = channel.open_owned(thread, "/native", true).expect("ext4 client directory");
            assert_eq!(directory.relative_metadata("soft", true).unwrap().inode, stat.inode);
            assert_eq!(directory.relative_metadata("soft", false).unwrap().mode & 0xf000, 0xa000);
            assert_eq!(directory.relative_metadata("missing", true), Err(Error::NotFound));
            assert!(matches!(directory.open_relative_kind("hard/child",aluminos_ext4::OpenKind::Any,true),Err(Error::NotDirectory)));
            assert_eq!(directory.relative_metadata("soft/child",true),Err(Error::NotDirectory));
            assert!(matches!(opened.open_relative("child",false),Err(Error::NotDirectory)));
            let relative = directory.open_relative("renamed/../hard", false).expect("ext4 relative client open");
            assert_eq!(relative.metadata().unwrap().inode, stat.inode);
            let mut relative_bytes = [0; 2];
            assert_eq!(relative.read_at(0, &mut relative_bytes), Ok(2));
            assert_eq!(relative_bytes, [3,20]);
            drop(relative);
            let page = directory.read_directory(None).expect("ext4 client listing");
            assert_eq!(page.next(), None);
            assert_eq!(page.entries().len(), 5);
            drop(directory); // Returned data outlives the descriptor and queued close.
            for name in [b".".as_slice(), b"..", b"renamed", b"hard", b"soft"] {
                assert_eq!(page.entries().iter().filter(|entry| entry.name == name).count(), 1);
            }
            drop(page);
            let directory = crate::ext4_native::File::adopt(channel.open_owned(thread, "/native", true).unwrap(), 1,
                aluminos_native_services::Access::Read, aluminos_native_services::Permissions { read: true, write: false, execute: true }).unwrap();
            let snapshot = directory.snapshot_directory().unwrap();
            drop(directory);
            use aluminos_native_services::DirectorySnapshot;
            assert_eq!(snapshot.len(), 5);
            for (name, kind) in [(b".".as_slice(), aluminos_native_services::FileKind::Directory), (b"..", aluminos_native_services::FileKind::Directory),
                (b"renamed", aluminos_native_services::FileKind::Directory), (b"hard", aluminos_native_services::FileKind::Regular), (b"soft", aluminos_native_services::FileKind::Symlink)] {
                let entry = (0..snapshot.len()).filter_map(|n| snapshot.entry(n)).find(|e| e.name == name).unwrap();
                assert_eq!(entry.kind, kind); assert!(entry.object != 0);
            }
            assert!(snapshot.entry(snapshot.len()).is_none());
            drop(snapshot);
            let directory = crate::ext4_native::File::adopt(channel.open_owned(thread, "/pages", true).unwrap(), 1,
                aluminos_native_services::Access::Read, aluminos_native_services::Permissions { read: true, write: false, execute: true }).unwrap();
            let snapshot = directory.snapshot_directory().unwrap(); drop(directory);
            assert_eq!(snapshot.len(),37);
            for index in 0..35u8 {
                let name=[b'f',b'0'+index/10,b'0'+index%10];
                let entries=(0..snapshot.len()).filter_map(|n|snapshot.entry(n));
                assert_eq!(entries.filter(|e|e.name==name&&e.kind==aluminos_native_services::FileKind::Regular).count(),1);
            }
            assert!(snapshot.entry(usize::MAX).is_none()); drop(snapshot);
            let native = crate::ext4_native::File::adopt(
                channel.open_owned(thread, "/native/soft", false).unwrap(), 1,
                aluminos_native_services::Access::ReadWrite,
                aluminos_native_services::Permissions { read: true, write: true, execute: false }).unwrap();
            assert!(matches!(native.snapshot_directory(), Err(aluminos_native_services::Error::NotDirectory)));
            assert_eq!(native.metadata().unwrap().object, u64::from(stat.inode));
            let now = aluminos_native_services::Timestamp { seconds: 123456789, nanos: 0 };
            let offset = 256 + index * 4;
            let changed = [0x5a, index as u8];
            let result = native.write(aluminos_native_services::WritePosition::At(offset as u64), &changed, now).unwrap();
            assert_eq!((result.bytes, result.next), (2, offset as u64 + 2));
            native.sync(index == 0).unwrap();
            let mut observed = [0; 2]; assert_eq!(native.read_at(offset as u64, &mut observed), Ok(2)); assert_eq!(observed, changed);
            let original = [((offset * 17 + 3) % 251) as u8, (((offset + 1) * 17 + 3) % 251) as u8];
            native.write(aluminos_native_services::WritePosition::At(offset as u64), &original, now).unwrap();
            native.sync(false).unwrap();
            {
                use aluminos_native_services::{ComponentId,FileLockKind as K,Error as E,Access,Permissions};
                let first=ComponentId::assigned(110).unwrap();let second=ComponentId::assigned(111).unwrap();
                // Another open and a different reporting label still refer to
                // the same channel/inode and must share advisory locks.
                let alias=crate::ext4_native::File::adopt(channel.open_owned(thread,"/native/soft",false).unwrap(),99,
                    Access::Read,Permissions{read:true,write:false,execute:false}).unwrap();
                native.set_lock(first,4096,0,Some(K::Write)).unwrap();
                assert!(native.query_lock(first,4096,1,K::Write).unwrap().is_none());
                let conflict=alias.query_lock(second,8192,1,K::Read).unwrap().unwrap();
                assert_eq!((conflict.owner,conflict.start,conflict.length,conflict.kind),(first,4096,0,K::Write));
                assert_eq!(alias.set_lock(second,8192,1,Some(K::Read)),Err(E::CompareMismatch));
                assert_eq!(alias.set_lock(second,0,1,Some(K::Write)),Err(E::BadHandle));
                alias.release_locks(first).unwrap();
                assert!(native.query_lock(second,8192,1,K::Read).unwrap().is_none());
                alias.set_lock(second,0,1,Some(K::Read)).unwrap();
                assert_eq!(native.set_lock(first,0,1,Some(K::Write)),Err(E::CompareMismatch));
                alias.release_locks(second).unwrap();
            }
            drop(native);
            let readonly = crate::ext4_native::File::adopt(channel.open_owned(thread, "/native/soft", false).unwrap(), 1,
                aluminos_native_services::Access::Read, aluminos_native_services::Permissions { read: true, write: false, execute: false }).unwrap();
            assert!(matches!(readonly.write(aluminos_native_services::WritePosition::At(0), b"bad", now), Err(aluminos_native_services::Error::Denied)));
            drop(readonly);
            drop(opened);
            assert_eq!(channel.seal(thread),Err(Error::State)); // deferred close is still pending
            // More total opens than the session/table capacity detect leaked
            // descriptions or premature slot reuse across asynchronous close.
            for _ in 0..40 {
                let temporary = channel.open_owned(thread, "/native/soft", false).expect("ext4 recycled open");
                assert_eq!(temporary.metadata().unwrap().size, 4096);
                drop(temporary);
                thread.yield_now();
            }
            if index == 0 {
                while done.get() == 0 { thread.yield_now(); }
                let result = (|| -> Result<(), &'static str> {
                    let append = crate::ext4_native::File::adopt(channel.open_owned(thread, "/native/soft", false).map_err(|_| "append open")?, 1,
                        aluminos_native_services::Access::ReadWrite, aluminos_native_services::Permissions { read: true, write: true, execute: false }).map_err(|_| "append adopt")?;
                    let written = append.write(aluminos_native_services::WritePosition::Append, b"append", now).map_err(|error| match error { aluminos_native_services::Error::Unsupported => "append unsupported", _ => "append write" })?;
                    let empty = append.write(aluminos_native_services::WritePosition::Append, b"", now).map_err(|_| "empty append")?;
                    if (empty.bytes, empty.next) != (0,4102) { return Err("empty append position") }
                    if (written.bytes, written.next) != (6,4102) { return Err("append position") }
                    append.sync(true).map_err(|_| "append sync")?;
                    let mut tail = [0; 6]; if append.read_at(4096, &mut tail).map_err(|_| "append read")? != 6 || &tail != b"append" { return Err("append readback") }
                    append.truncate(4096, now).map_err(|error| match error { aluminos_native_services::Error::Unsupported => "append restore unsupported", _ => "append restore" })?;
                    append.sync(false).map_err(|_| "append restore sync")?;
                    if append.metadata().map_err(|_| "append restore metadata")?.length != 4096 { return Err("append restore size") }
                    drop(append);
                    qualify_namespace(channel, thread, now)?;
                    let mount=crate::ext4_native::Mount::new(channel,thread,1,1000,1000,
                        aluminos_native_services::Permissions{read:true,write:true,execute:true});
                    crate::ext4_libc::qualify(host,mount,now).map_err(|_|"libc mount descriptors")?;
                    qualify_backend(host,frames,service.channel(),scheduler).map_err(|_|{
                        if let Some(error)=crate::ext4_abi::failure(){return error}
                        "production ext4 backend"
                    })?;
                    Ok(())
                })();
                if let Err(error) = result { failure.set(Some(error)); }
                if failure.get().is_none() { channel.qualify_close_pressure(thread); }
            }
            done.set(done.get() + 1);
            channel.notify_owner(thread);
            Exit(0)
        })).map_err(|_| "ext4 client spawn")?);
    }
    drop(setup);
    let started=host.now_ns();
    // Includes native descriptors and production C ABI transactions. This is
    // a watchdog ceiling, not an observation delay; stop immediately on join.
    let deadline = started.checked_add(30_000_000_000).unwrap_or_else(||crate::component_runtime::fatal("ext4 task clock"));
    loop {
        match scheduler.run(1000) {
            Ok(RunResult::Idle { next_deadline: None }) => break,
            Ok(RunResult::Budget) if host.now_ns() < deadline => {},
            result => {
                writeln!(out,"AluminOS: EXT4 dispatch failure={result:?} elapsed-ns={} completed-clients={} operations={}",host.now_ns().saturating_sub(started),done.get(),operations.get()).ok();
                crate::component_runtime::fatal("ext4 task dispatch")
            },
        }
    }
    for client in &mut clients { if scheduler.try_join(client) != Ok(Some(Exit(0))) { crate::component_runtime::fatal("ext4 client join"); } }
    if scheduler.try_join(&mut owner_task) != Ok(Some(Exit(0))) { crate::component_runtime::fatal("ext4 owner join"); }
    // Joining is not enough: the closed channel must reject stale backend
    // references without reserving slots, submitting I/O or waiting on a dead owner.
    assert_eq!(channel.seal(&*scheduler),Ok(()));
    assert!(matches!(channel.open_owned(&*scheduler,"/native/soft",false),Err(Error::State)));
    let request={let _mask=Mask::new(host);aluminos_ext4::owner::Request::PathMetadata{path:alloc::string::String::from("/native/soft"),follow:true}};
    assert!(matches!(channel.call(&*scheduler,request),Err(Error::State)));
    assert_eq!(service.run(&*scheduler,||true),Err(Error::State));
    let _cleanup = Mask::new(host);
    drop(clients);
    if let Some(error) = failure.get() { return Err(error) }
    let (waits, wakes) = channel.wait_counts();
    if operations.get() != 32 || waits == 0 || wakes == 0 || !channel.idle() || channel.retirement_status() != (0, None) { return Err("ext4 task evidence") }
    crate::ext4_smp::report(out);
    let owner=service.take_owner().map_err(|_|"ext4 task owner retained")?;
    assert!(service.take_owner().is_err());Ok(owner)
}

fn qualify_namespace(channel: &Channel<'_>, thread: &dyn aluminos_scheduler::Thread, now: aluminos_native_services::Timestamp) -> Result<(), &'static str> {
    use aluminos_native_services::{Access,Permissions,WritePosition,Error};
    let grants=Permissions{read:true,write:true,execute:true};
    let directory=crate::ext4_native::File::adopt(channel.open_owned(thread,"/native",true).map_err(|_|"namespace parent open")?,1,Access::Read,grants).map_err(|_|"namespace parent adopt")?;
    let denied=crate::ext4_native::File::adopt(channel.open_owned(thread,"/native",true).map_err(|_|"namespace denied open")?,1,Access::Read,Permissions{write:false,..grants}).map_err(|_|"namespace denied adopt")?;
    let mut options=aluminos_ext4::CreateOptions{mode:0x41ed,uid:1000,gid:1000,generation:100,seconds:now.seconds as u64,nanoseconds:now.nanos};
    if !matches!(denied.create("denied",options),Err(Error::Denied)){return Err("namespace write authority")}
    drop(denied);
    if !matches!(directory.create("../outside",options),Err(Error::Unsupported)){return Err("namespace name boundary")}
    directory.create("work",options).map_err(|_|"native mkdir")?;
    let work=crate::ext4_native::File::adopt(channel.open_owned(thread,"/native/work",true).map_err(|_|"native work open")?,1,Access::Read,grants).map_err(|_|"native work adopt")?;
    options.mode=0x81a4;options.generation=101;
    let file=work.create_open("created",options,Access::ReadWrite,grants).map_err(|_|"native exclusive create open")?;
    let inode=file.metadata().map_err(|_|"native new inode")?.object;
    if !matches!(work.create_open("created",options,Access::ReadWrite,grants),Err(Error::AlreadyExists)){return Err("native exclusive duplicate")}
    file.write(WritePosition::At(0),b"retain",now).map_err(|_|"native created write")?;
    file.write(WritePosition::At(4),b"ined",now).map_err(|_|"native sequential write")?;
    // Native open flags operate on a resolved capability, before publishing it
    // to libc. Rejections must preserve the existing file and other aliases.
    {
    let options=aluminos_native_services::OpenOptions{access:Access::ReadWrite,create:false,exclusive:false,truncate:false,directory:false,follow_links:true,permissions:Permissions{read:false,write:false,execute:false}.into()};
    let open=|path:&str,options:aluminos_native_services::OpenOptions,permissions|{
        crate::ext4_native::Mount::new(channel,thread,1,1000,1000,permissions).open(path,options,now)
    };
    use aluminos_native_services::Error as NativeError;
    for (request,permissions,expected) in [
        (aluminos_native_services::OpenOptions{access:Access::Read,truncate:true,..options},grants,NativeError::Denied),
        (aluminos_native_services::OpenOptions{create:true,exclusive:true,truncate:true,permissions: grants.into(),..options},grants,NativeError::AlreadyExists),
        (aluminos_native_services::OpenOptions{directory:true,truncate:true,..options},grants,NativeError::NotDirectory),
        (aluminos_native_services::OpenOptions{truncate:true,..options},Permissions{write:false,..grants},NativeError::Denied),
    ]{
        match open("/native/work/created",request,permissions){Err(error) if error==expected=>{},_=>return Err("native open rejection")}
        if file.metadata().map_err(|_|"native rejected open stat")?.length!=8{return Err("native rejected open changed length")}
    }
    if !matches!(open("/native/work",options,grants),Err(NativeError::IsDirectory)){return Err("native writable directory open")}
    let opened_dir=open("/native/work",aluminos_native_services::OpenOptions{access:Access::Read,..options},grants).map_err(|_|"native generic directory open")?;
    if opened_dir.metadata().map_err(|_|"native directory open stat")?.kind!=aluminos_native_services::FileKind::Directory{return Err("native directory open kind")}
    let mount=crate::ext4_native::Mount::new(channel,thread,1,1000,1000,grants);
    let relative=mount.open_relative(&opened_dir,"created",options,now).map_err(|_|"mount relative open")?;
    if relative.metadata().map_err(|_|"mount relative stat")?.object!=inode{return Err("mount relative identity")}
    let foreign=crate::ext4_native::Mount::new(channel,thread,2,1000,1000,grants);
    if !matches!(foreign.open_relative(&opened_dir,"created",options,now),Err(NativeError::Denied)){return Err("mount storage isolation")}
    let readonly=crate::ext4_native::Mount::new(channel,thread,1,1000,1000,Permissions{write:false,..grants});
    if !matches!(readonly.open_relative(&opened_dir,"created",options,now),Err(NativeError::Denied)){return Err("mount relative grant limit")}
    let initial=mount.open("/native/work/missing",aluminos_native_services::OpenOptions{create:true,..options},now).map_err(|_|"mount initial creation handle")?;
    if initial.metadata().map_err(|_|"mount zero mode stat")?.stored.ok_or("mount stored mode")?.mode!=0{return Err("mount zero mode")}
    initial.write(WritePosition::At(0),b"initial",now).map_err(|_|"mount initial handle write")?;
    if !matches!(mount.open("/native/work/missing",options,now),Err(NativeError::Denied)){return Err("mount zero mode reopen")}
    mount.remove("/native/work/missing",false,now).map_err(|_|"mount zero mode cleanup")?;drop(initial);
    if !matches!(mount.open("/native/soft",aluminos_native_services::OpenOptions{follow_links:false,..options},now),Err(NativeError::SymlinkLoop)){return Err("mount nofollow")}
    let create=aluminos_native_services::OpenOptions{create:true,exclusive:true,permissions:Permissions{read:true,write:true,execute:false}.into(),..options};
    if !matches!(readonly.open("/native/work/denied-create",aluminos_native_services::OpenOptions{access:Access::Read,permissions:Permissions{read:true,write:false,execute:false}.into(),..create},now),Err(NativeError::Denied)){return Err("readonly mount namespace mutation")}
    let mounted=mount.open("/native/work/mounted",create,now).map_err(|_|"mount exclusive create")?;
    let created_stat=mounted.metadata().map_err(|_|"mount created stat")?;
    let stored=created_stat.stored.ok_or("mount created stored stat")?;
    if stored.owner!=1000||stored.group!=1000||stored.mode!=0o600{return Err("mount creation identity")}
    mounted.write(WritePosition::At(0),b"mounted",now).map_err(|_|"mount created write")?;
    if !matches!(mount.open_relative(&opened_dir,"mounted",create,now),Err(NativeError::AlreadyExists)){return Err("mount exclusive collision")}
    let another=mount.open_relative(&opened_dir,"relative-created",aluminos_native_services::OpenOptions{exclusive:false,..create},now).map_err(|_|"mount relative create")?;
    let reused=readonly.open("/native/work/mounted",aluminos_native_services::OpenOptions{access:Access::Read,create:true,..options},now).map_err(|_|"readonly mount existing O_CREAT")?;
    if reused.metadata().map_err(|_|"mount reused stat")?.object!=created_stat.object{return Err("mount reused identity")}
    if !matches!(readonly.open("/native/work/no-create",aluminos_native_services::OpenOptions{access:Access::Read,create:true,..options},now),Err(NativeError::Denied)){return Err("readonly missing O_CREAT")}
    drop(reused);
    let mut bytes=[0;7];if mounted.read_at(0,&mut bytes).map_err(|_|"mount collision data")?!=7||&bytes!=b"mounted"{return Err("mount collision modified data")}
    if !matches!(readonly.rename(Some(&opened_dir),"relative-created",None,"/native/work/mounted",now),Err(NativeError::Denied)){return Err("readonly mount rename")}
    if !matches!(foreign.rename(Some(&opened_dir),"relative-created",None,"/native/work/mounted",now),Err(NativeError::Denied)){return Err("foreign mount rename")}
    mount.rename(Some(&opened_dir),"relative-created",None,"/native/work/mounted",now).map_err(|_|"mount replacing rename")?;
    if mounted.read_at(0,&mut bytes).map_err(|_|"mount replaced open victim")?!=7||&bytes!=b"mounted"||mounted.metadata().map_err(|_|"mount replaced victim links")?.links!=0{return Err("mount replaced victim lifetime")}
    if mount.path_metadata("/native/work/mounted",true).map_err(|_|"mount replacement metadata")?.object!=another.metadata().map_err(|_|"mount source metadata")?.object{return Err("mount replacement identity")}
    mount.rename(None,"/native/work/mounted",Some(&opened_dir),"relative-created",now).map_err(|_|"mount absent rename")?;
    drop(another);drop(mounted);
    work.remove("relative-created",false,now).map_err(|_|"mount relative cleanup")?;
    drop(relative);drop(opened_dir);
    let truncated=open("/native/work/created",aluminos_native_services::OpenOptions{truncate:true,..options},grants).map_err(|_|"native truncating open")?;
    if file.metadata().map_err(|_|"native truncate alias stat")?.length!=0{return Err("native open truncate alias")}
    let mut empty=[0;1];if file.read_at(0,&mut empty).map_err(|_|"native truncate alias read")?!=0{return Err("native open truncate data")}
    truncated.write(WritePosition::At(0),b"retained",now).map_err(|_|"native truncated write")?;
    truncated.sync(false).map_err(|_|"native truncated sync")?;
    drop(truncated);
    }
    work.link("created",&directory,"alias",now).map_err(|_|"native hardlink")?;
    if !matches!(work.rename_noreplace("created",&directory,"alias",now),Err(Error::AlreadyExists)){return Err("native rename collision")}
    work.rename_noreplace("created",&directory,"moved",now).map_err(|_|"native move")?;
    options.generation=102;directory.symlink("jump",b"moved",options).map_err(|_|"native symlink")?;
    let mut target=[0xee;8];if directory.readlink("jump",&mut target).map_err(|_|"native readlink")?!=5||&target[..5]!=b"moved"||target[5..]!=[0xee;3]{return Err("native readlink bytes")}
    let mut short=[0;2];if directory.readlink("jump",&mut short).map_err(|_|"native short readlink")?!=2||&short!=b"mo"{return Err("native readlink truncation")}
    let stat=file.metadata().map_err(|_|"native created stat")?;if stat.object!=u64::from(inode)||stat.links!=2{return Err("native hardlink identity")}
    directory.remove("moved",false,now).map_err(|_|"native moved unlink")?;
    file.write(WritePosition::At(0),b"retained",now).map_err(|_|"native dirty before unlink")?;
    directory.remove("alias",false,now).map_err(|_|"native alias unlink")?;
    let mut bytes=[0;8];if file.read_at(0,&mut bytes).map_err(|_|"native orphan read")?!=8||&bytes!=b"retained"||file.metadata().map_err(|_|"native orphan stat")?.links!=0{return Err("native retained inode")}
    file.sync(true).map_err(|_|"native orphan fdatasync")?;
    file.write(WritePosition::At(0),b"orphaned",now).map_err(|_|"native dirty after unlink")?;
    file.sync(false).map_err(|_|"native orphan sync")?;
    if file.read_at(0,&mut bytes).map_err(|_|"native orphan reread")? != 8 || &bytes != b"orphaned" { return Err("native orphan lost writes"); }
    file.truncate(4, now).map_err(|_|"native orphan truncate")?;
    file.sync(false).map_err(|_|"native truncated orphan sync")?;
    if file.read_at(0,&mut bytes).map_err(|_|"native truncated orphan read")? != 4 || &bytes[..4] != b"orph" {
        return Err("native truncated orphan prefix");
    }
    drop(file);
    directory.remove("jump",false,now).map_err(|_|"native symlink unlink")?;
    drop(work);
    // Close the now-unlinked file and empty child directory before rmdir.
    while !channel.idle(){thread.yield_now();}
    directory.remove("work",true,now).map_err(|_|"native rmdir")?;
    directory.sync(false).map_err(|_|"native parent sync")?;
    Ok(())
}


fn qualify_backend(host:&'static BootstrapHost,frames:&'static Frames,channel:&'static Channel<'static>,scheduler:&'static crate::personality_backend::NativeScheduler)->aluminos_native_services::Result<()>{
    use aluminos_native_services::{self as n,NativeServices};
    use crate::personality_backend::{Backend,AssignedComponentId,PermissionPolicy,Hooks};
    fn context()->bool{crate::arch::runtime::current_cpu_index()==Some(0)}
    fn wall()->n::Result<n::Timestamp>{Ok(n::Timestamp{seconds:123456789,nanos:0})}
    fn entropy(_: &mut[u8])->n::Result<()>{Err(n::Error::Unsupported)}
    fn output(_: &[u8]){crate::component_runtime::fatal("unexpected ext4 backend output")}
    fn fatal()->!{crate::component_runtime::fatal("ext4 backend context")}
    let permissions=n::Permissions{read:true,write:true,execute:true};
    // SAFETY: sole foreground fixed home, permanently retained host/frames and
    // scheduler. Test hooks never schedule or call foreign code. ID 100 is
    // reserved to this retained component; backend is published only below.
    let mut backend=unsafe{Backend::new(host,frames,scheduler,AssignedComponentId::new(100)?,
        PermissionPolicy{root:permissions,maximum_created:permissions,allow_create:true},65536,
        Hooks{is_current_context:context,wall,entropy,output,diagnostic:output,fatal})}?;
    backend.install_ext4(crate::ext4_native::Mount::new(channel,scheduler,1,1000,1000,permissions))?;
    if backend.install_resources(&[])!=Err(n::Error::Busy){return Err(n::Error::Io)}
    let backend={let _mask=Mask::new(host);Box::leak(Box::new(backend))};
    backend.create_directory(b"/native/backend",permissions.into())?;
    let options=n::OpenOptions{access:n::Access::ReadWrite,create:true,exclusive:true,truncate:false,directory:false,follow_links:true,permissions:n::Permissions{read:true,write:true,execute:false}.into()};
    let directory=backend.open(b"/native/backend",n::OpenOptions{access:n::Access::Read,create:false,exclusive:false,directory:true,..options})?;
    let file=backend.relative_open(&directory,b"payload",options)?;
    if backend.write(&file,n::WritePosition::At(0),b"production")?.bytes!=10{return Err(n::Error::Io)}
    backend.sync_file(&file,false)?;
    if backend.path_metadata(b"/native/backend/payload",true)?.length!=10{return Err(n::Error::Io)}
    backend.truncate_file(&file,4)?;
    backend.relative_remove(&directory,b"payload",false)?;
    let mut bytes=[0;8];if backend.read_at(&file,0,&mut bytes)?!=4||&bytes[..4]!=b"prod"{return Err(n::Error::Io)}
    if backend.metadata(&file)?.links!=0{return Err(n::Error::Io)}
    drop(file);
    let snapshot=backend.snapshot_directory(&directory)?;
    use n::DirectorySnapshot;if snapshot.len()!=2{return Err(n::Error::Io)}drop(snapshot);drop(directory);
    // Rmdir rejects still-open directory handles; let the owner retire them.
    while channel.retirement_status().0!=0{scheduler.yield_now();}
    backend.remove(b"/native/backend",true)?;
    if !matches!(backend.open(b"/native/backend",n::OpenOptions{create:false,..options}),Err(n::Error::Missing)){return Err(n::Error::Io)}
    crate::ext4_abi::qualify(backend,channel,scheduler)?;
    Ok(())
}
