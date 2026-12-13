use aluminos_libc_native_runtime::{abi, descriptors::*, lifecycle::*, memory::*, native::*};
use std::{
    alloc::{Layout, dealloc},
    ptr::NonNull,
    sync::atomic::AtomicI32,
};
mod support;
use support::*;
fn options() -> OpenOptions {
    abi::open(2, 0).unwrap().native
}
#[test]
fn exact_free_and_zero_fill() {
    let b = Backend::new();
    let mut ledger = Ledger::<Pages, 2>::default();
    let p = ledger.allocate(&b, 4097).unwrap();
    assert_eq!(p.as_ptr() as usize % 4096, 0);
    assert!(
        unsafe { std::slice::from_raw_parts(p.as_ptr(), 8192) }
            .iter()
            .all(|x| *x == 0)
    );
    assert_eq!(unsafe { ledger.free(p, 8192) }, Err(Error::Invalid));
    assert_eq!(
        unsafe { ledger.free(NonNull::new(p.as_ptr().wrapping_add(1)).unwrap(), 4097) },
        Err(Error::Invalid)
    );
    assert_eq!(b.pages.get(), 0);
    assert_eq!(ledger.outstanding(), 1);
    unsafe { ledger.free(p, 4097) }.unwrap();
    assert_eq!(b.pages.get(), 0); // Unpublished backing is retained separately.
    assert_eq!(ledger.outstanding(), 0);
    drop(ledger.retire_cached());
    assert_eq!(b.pages.get(), 1);
    assert_eq!(unsafe { ledger.free(p, 4097) }, Err(Error::Invalid));
}
#[test]
fn allocation_failure_preserves_ledger() {
    let b = Backend::new();
    let mut ledger = Ledger::<Pages, 1>::default();
    assert_eq!(ledger.allocate(&b, 0), Err(Error::Invalid));
    assert_eq!(ledger.allocate(&b, usize::MAX), Err(Error::Overflow));
    b.fail.set(true);
    assert_eq!(ledger.allocate(&b, 1), Err(Error::Exhausted));
    assert_eq!(ledger.outstanding(), 0);
    b.fail.set(false);
    let p = ledger.allocate(&b, 1).unwrap();
    assert_eq!(ledger.allocate(&b, 1), Err(Error::Exhausted));
    unsafe { ledger.free(p, 1) }.unwrap();
}
#[test]
fn dropping_ledger_does_not_reclaim_live_c_pointer() {
    let b = Backend::new();
    let p;
    {
        let mut ledger = Ledger::<Pages, 1>::default();
        p = ledger.allocate(&b, 1).unwrap();
    }
    assert_eq!(b.pages.get(), 0);
    unsafe {
        p.as_ptr().write(7);
        assert_eq!(p.as_ptr().read(), 7);
        dealloc(p.as_ptr(), Layout::from_size_align(4096, 4096).unwrap());
    }
}
#[test]
fn dup_shares_cursor_and_last_close_owns_file() {
    let b = Backend::new();
    let mut d = Descriptors::<File, 4>::default();
    let a = d.open(&b, b"/file", options(), false, true).unwrap();
    d.dup2(a, 3, false, |_|{}).unwrap();
    assert_eq!(d.is_unique(a), Ok(false));
    assert!(!d.close_on_exec(3).unwrap());
    let mut out = [0; 2];
    assert_eq!(d.read(&b, a, &mut out), Ok(2));
    assert_eq!(&out, b"ab");
    assert_eq!(d.read(&b, 3, &mut out), Ok(2));
    assert_eq!(&out, b"cd");
    assert_eq!(d.cursor(a), Ok(4));
    d.close(a, |_|{}).unwrap();
    assert_eq!(b.files.get(), 0);
    assert_eq!(d.is_unique(3), Ok(true));
    d.close(3, |_|{}).unwrap();
    assert_eq!(b.files.get(), 1);
    assert_eq!(d.close(3, |_|{}), Err(Error::BadHandle));
}
#[test]
fn dup_replacement_and_alias_replacement() {
    let b = Backend::new();
    let mut d = Descriptors::<File, 4>::default();
    let a = d.open(&b, b"a", options(), false, false).unwrap();
    let target = d.open(&b, b"b", options(), false, false).unwrap();
    assert_eq!(d.dup2(-1, target, false, |_|{}), Err(Error::BadHandle));
    assert_eq!(b.files.get(), 0);
    d.dup2(a, target, true, |_|{}).unwrap();
    assert_eq!(b.files.get(), 1);
    assert!(d.close_on_exec(target).unwrap());
    d.dup2(a, target, false, |_|{}).unwrap();
    assert_eq!(b.files.get(), 1);
    assert_eq!(d.dup2(a, a, true, |_|{}), Err(Error::Invalid));
    d.dup2(a, a, false, |_|{}).unwrap();
    drop(d);
    assert_eq!(b.files.get(), 2);
}
#[test]
fn capacity_checked_before_native_open() {
    let b = Backend::new();
    let mut d = Descriptors::<File, 1>::default();
    d.open(&b, b"a", options(), false, false).unwrap();
    assert_eq!(
        d.open(&b, b"b", options(), false, false),
        Err(Error::HandleLimit)
    );
    assert_eq!(b.opens.get(), 1);
}
#[test]
fn error_io_and_seek_preserve_cursor_and_buffers() {
    let b = Backend::new();
    let mut d = Descriptors::<File, 2>::default();
    let fd = d.open(&b, b"a", options(), false, false).unwrap();
    let mut out = [0xaa; 2];
    b.fail.set(true);
    assert_eq!(d.read(&b, fd, &mut out), Err(Error::Io));
    assert_eq!(out, [0xaa; 2]);
    assert_eq!(d.cursor(fd), Ok(0));
    assert_eq!(d.write(&b, fd, b"x"), Err(Error::ReadOnly));
    assert_eq!(d.cursor(fd), Ok(0));
    assert_eq!(d.seek(&b, fd, -1, SeekFrom::Start), Err(Error::Invalid));
    d.seek(&b, fd, i64::MAX, SeekFrom::Start).unwrap();
    assert_eq!(d.seek(&b, fd, 1, SeekFrom::Current), Err(Error::Overflow));
    assert_eq!(d.cursor(fd), Ok(i64::MAX as u64));
    b.fail.set(false);
    assert_eq!(d.read(&b, fd, &mut out), Err(Error::Overflow));
    assert_eq!(out, [0xaa; 2]);
}
#[test]
fn append_and_independent_opens() {
    let b = Backend::new();
    let mut d = Descriptors::<File, 3>::default();
    let a = d.open(&b, b"a", options(), true, false).unwrap();
    let other = d.open(&b, b"a", options(), false, false).unwrap();
    assert_eq!(d.write(&b, a, b"XY"), Ok(2));
    assert_eq!(d.cursor(a), Ok(8));
    assert_eq!(d.cursor(other), Ok(0));
    assert_eq!(&*b.data.borrow(), b"abcdefXY");
}
#[test]
fn abi_validation_and_identity() {
    assert_eq!(abi::open(3, 0), Err(Error::Invalid));
    assert_eq!(abi::open(0x40000000, 0), Err(Error::Unsupported));
    assert_eq!(abi::open(0o100 | 2, 0o1777), Err(Error::Unsupported));
    for mode in 0..=0o777 {
        let p=abi::open(0o100 | 2,mode).unwrap().native.permissions;
        let bits=|g:Permissions|u32::from(g.read)*4|u32::from(g.write)*2|u32::from(g.execute);
        assert_eq!((bits(p.owner)<<6)|(bits(p.group)<<3)|bits(p.other),mode);
        assert_eq!(p.owner_only().is_ok(),mode&0o77==0);
    }
    assert_eq!(
        abi::timeout(abi::Timespec {
            seconds: -1,
            nanos: 0
        }),
        Err(Error::Invalid)
    );
    assert_eq!(
        abi::timeout(abi::Timespec {
            seconds: 0,
            nanos: 1_000_000_000
        }),
        Err(Error::Invalid)
    );
    assert_eq!(abi::clock(0), Ok(Clock::Wall));
    assert_eq!(abi::clock(1), Ok(Clock::Monotonic));
    assert_eq!(abi::clock(4), Ok(Clock::Monotonic));
    assert_eq!(abi::clock(999), Err(Error::Invalid));
    assert_eq!(abi::dup_flags(1), Err(Error::Invalid));
    assert_eq!(TaskId::assigned(0), Err(Error::Invalid));
    assert_eq!(ComponentId::assigned(u32::MAX), Err(Error::Overflow));
    assert_eq!(abi::errno(Error::CompareMismatch), 11);
    assert_eq!(abi::errno(Error::TimedOut), 110);
}
#[test]
fn lifecycle_reentry_and_once_only() {
    let mut life = Lifecycle::default();
    assert_eq!(life.begin_fini(), Err(Error::Busy));
    life.begin_start().unwrap();
    assert_eq!(life.begin_start(), Err(Error::Busy));
    life.complete_start(true).unwrap();
    assert_eq!(life.begin_fini(), Ok(true));
    assert_eq!(life.begin_fini(), Ok(false));
    life.complete_fini().unwrap();
    assert_eq!(life.begin_fini(), Ok(false));
    assert_eq!(life.begin_start(), Err(Error::Busy));
}
#[test]
fn raw_monotonic_reads_preserve_nanoseconds_and_backend_errors() {
    use aluminos_libc_native_runtime::services::Services;
    let b = Backend::new();
    let services = Services(&b);
    b.time.set(Some(Timestamp { seconds: 17, nanos: 123_456_789 }));
    let raw = services.clock(4).unwrap();
    let monotonic = services.clock(1).unwrap();
    assert_eq!((raw.seconds, raw.nanos), (17, 123_456_789));
    assert_eq!((raw.seconds, raw.nanos), (monotonic.seconds, monotonic.nanos));
    b.time.set(None);
    assert!(matches!(services.clock(4), Err(Error::Unsupported)));
    b.time.set(Some(Timestamp { seconds: 17, nanos: 1_000_000_000 }));
    assert!(matches!(services.clock(4), Err(Error::Io)));
}
#[test]
fn scheduling_forwarding_errors_and_real_ids() {
    use aluminos_libc_native_runtime::services::Services;
    let b = Backend::new();
    let services = Services(&b);
    let word = AtomicI32::new(4);
    assert_eq!(services.futex_tid(), 23);
    assert_eq!(services.component_id(), 19);
    assert_eq!(services.wait(&word, 3, None), Err(Error::CompareMismatch));
    assert_eq!(b.waits.get(), 0);
    assert_eq!(
        services.wait(
            &word,
            4,
            Some(abi::Timespec {
                seconds: 0,
                nanos: -1
            })
        ),
        Err(Error::Invalid)
    );
    assert_eq!(b.waits.get(), 0);
    assert_eq!(services.wait(&word, 4, None), Err(Error::TimedOut));
    assert_eq!(b.waits.get(), 1);
    assert_eq!(services.wake(&word, true), Err(Error::Missing));
    services.yield_now();
    assert_eq!(b.yields.get(), 1);
    let mut bytes = [0x44; 16];
    assert_eq!(services.entropy(&mut bytes), Err(Error::Unsupported));
    assert_eq!(bytes, [0x44; 16]);
}

#[test]
fn fontconfig_largefile_read_is_native_64_bit_read() {
    let base = abi::open(abi::O_CLOEXEC, 0).unwrap();
    assert_eq!(abi::open(abi::O_LARGEFILE | abi::O_CLOEXEC, 0), Ok(base));
    assert_eq!(abi::open(abi::O_LARGEFILE | 0x40000000, 0), Err(Error::Unsupported));
}

#[test]
fn persistent_filesystem_errors_remain_distinct_from_memory_and_io_failures() {
    for (error, number) in [(Error::NoSpace,28),(Error::DirectoryNotEmpty,39),
        (Error::TooManyLinks,31),(Error::SymlinkLoop,40),
        (Error::Exhausted,12),(Error::Io,5)] {
        assert_eq!(abi::errno(error),number);
    }
}

#[test]
fn symlink_metadata_and_directory_records_preserve_the_link_kind() {
    use aluminos_libc_native_runtime::{activation::{StatPolicy,Principal},directory};
    let policy=StatPolicy{volumes: &[aluminos_libc_native_runtime::activation::StorageDevice { storage: 2, device: 91 }],principal:Principal{uid:12,gid:34},
        block_size:4096,read_mode:0o444,write_mode:0o222,execute_mode:0o111,diagnostic_device:92};
    let time=Timestamp{seconds:123456789,nanos:123};
    let metadata=Metadata{object:17,storage:2,stored:None,kind:FileKind::Symlink,length:15,links:2,
        permissions:Permissions{read:true,write:true,execute:true},accessed:time,modified:time,changed:time};
    let stat=policy.convert(metadata).unwrap();
    assert_eq!(stat.mode,0o120777);assert_eq!(stat.inode,17);assert_eq!(stat.size,15);
    assert_eq!(stat.links,2);assert_eq!(stat.special_device,0);
    let mut bytes=[0xff;64];
    let length=directory::encode(DirectoryEntry{object:17,kind:FileKind::Symlink,name:b"link"},32,&mut bytes).unwrap();
    assert_eq!(length,24);assert_eq!(bytes[18],10);assert_eq!(&bytes[19..24],b"link\0");
    assert_eq!(u64::from_le_bytes(bytes[0..8].try_into().unwrap()),17);
    // Following a link supplies target metadata and retains its real kind.
    let target=policy.convert(Metadata{kind:FileKind::Regular,..metadata}).unwrap();
    assert_eq!(target.mode,0o100777);
    let device=Metadata{storage:0,kind:FileKind::Null,..metadata};
    let stat=policy.convert(device).unwrap();
    assert_eq!(stat.device,0);assert_eq!(stat.mode,0o020777);
    assert_eq!(policy.convert(Metadata{kind:FileKind::Regular,..device}).err(),Some(Error::Unsupported));
    assert_eq!(policy.convert(Metadata{storage:3,..device}).err(),Some(Error::Unsupported));
}

#[test]
fn pread_pin_survives_close_and_descriptor_reuse_without_moving_cursor() {
    let backend=Backend::new();let mut table=Descriptors::<File,4>::default();
    let original=table.open(&backend,b"original",options(),false,false).unwrap();
    table.dup2(original,3,false, |_|{}).unwrap();
    let pinned=table.prepare_pread(original,2,2).unwrap();
    table.close(original, |_|{}).unwrap();table.close(3, |_|{}).unwrap();
    assert_eq!(backend.files.get(),0);
    let replacement=table.open(&backend,b"/dir",options(),false,false).unwrap();
    assert_eq!(replacement,original);
    let mut directory_bytes=[0;2];assert_eq!(table.pread(&backend,replacement,0,&mut directory_bytes),Err(Error::NotSeekable));
    let mut bytes=[0;2];assert_eq!(pinned.read(&backend,&mut bytes),Ok(2));assert_eq!(&bytes,b"cd");
    assert_eq!(table.cursor(replacement),Ok(0));
    drop(pinned);assert_eq!(backend.files.get(),1);
    table.close(replacement, |_|{}).unwrap();assert_eq!(backend.files.get(),2);
}
#[test]
fn pread_pin_rejects_invalid_access_and_preserves_shared_cursor() {
    let backend=Backend::new();let mut table=Descriptors::<File,4>::default();
    let file=table.open(&backend,b"file",options(),false,false).unwrap();
    let pinned=table.prepare_pread(file,1,2).unwrap();
    let mut ordinary=[0;3];assert_eq!(table.read(&backend,file,&mut ordinary),Ok(3));
    let mut bytes=[0xee;2];assert_eq!(pinned.read(&backend,&mut bytes[..1]),Err(Error::Invalid));assert_eq!(bytes,[0xee;2]);
    assert_eq!(pinned.read(&backend,&mut bytes),Ok(2));assert_eq!(&bytes,b"bc");assert_eq!(table.cursor(file),Ok(3));
    assert!(matches!(table.prepare_pread(file,-1,2),Err(Error::Invalid)));
    let mut write=options();write.access=Access::Write;
    let file=table.open(&backend,b"write",write,false,false).unwrap();
    assert!(matches!(table.prepare_pread(file,0,1),Err(Error::BadHandle)));
}

#[test]
fn pinned_directory_identity_survives_replacement() {
    let backend=Backend::new();let mut table=Descriptors::<File,2>::default();
    let directory=table.open(&backend,b"/dir",options(),false,false).unwrap();
    let pinned=table.pin(directory).unwrap();table.close(directory, |_|{}).unwrap();
    let regular=table.open(&backend,b"file",options(),false,false).unwrap();assert_eq!(regular,directory);
    assert_eq!(backend.metadata(&pinned).unwrap().kind,FileKind::Directory);
    assert_eq!(table.metadata(&backend,regular).unwrap().kind,FileKind::Regular);
    assert_eq!(backend.files.get(),0);drop(pinned);assert_eq!(backend.files.get(),1);
}

#[test]
fn pinned_io_serializes_aliases_across_close_and_reuse() {
    use std::sync::{Arc, Mutex, Condvar, mpsc::sync_channel};
    let backend = Backend::new();
    let mut table = Descriptors::<File, 4>::default();
    let fd = table.open(&backend, b"file", options(), false, false).unwrap();
    table.dup2(fd, 3, false, |_|{}).unwrap();
    let first = table.prepare_io(fd).unwrap();
    let second = table.prepare_io(3).unwrap();
    let pair = Arc::new((Mutex::new(0usize), Condvar::new()));
    let (started_tx, started_rx) = sync_channel(1);
    let (release_tx, release_rx) = sync_channel(1);
    let (park_tx, park_rx) = sync_channel(1);
    let first_pair = pair.clone();
    let a = std::thread::spawn(move || {
        let mut b = Backend::new(); b.park_pair = Some(first_pair);
        *b.io_hook.borrow_mut() = Some(Box::new(move || {
            started_tx.send(()).unwrap();
            release_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        }));
        let mut out = [0; 2]; assert_eq!(first.read(&b, &mut out), Ok(2)); out
    });
    started_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    let b = std::thread::spawn(move || {
        let mut b = Backend::new(); b.park_pair = Some(pair); b.park_entered = Some(park_tx);
        let mut out = [0; 2]; assert_eq!(second.read(&b, &mut out), Ok(2));
        assert!(b.waits.get() > 0); out
    });
    park_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    table.close(fd, |_|{}).unwrap(); table.close(3, |_|{}).unwrap();
    let replacement = table.open(&backend, b"replacement", options(), false, false).unwrap();
    assert_eq!(replacement, fd); assert_eq!(backend.files.get(), 0);
    release_tx.send(()).unwrap();
    assert_eq!(a.join().unwrap(), *b"ab"); assert_eq!(b.join().unwrap(), *b"cd");
    assert_eq!(table.cursor(replacement), Ok(0)); assert_eq!(backend.files.get(), 1);
}
#[test]
fn pinned_io_errors_release_cursor_and_append_updates_alias() {
    let backend = Backend::new(); let mut table = Descriptors::<File, 4>::default();
    let fd = table.open(&backend, b"file", options(), true, false).unwrap();
    table.dup2(fd, 3, false, |_|{}).unwrap();
    let io = table.prepare_io(fd).unwrap();
    backend.fail.set(true); let mut out = [0xee; 2];
    assert_eq!(io.read(&backend, &mut out), Err(Error::Io)); assert_eq!(out, [0xee; 2]);
    assert_eq!(io.write(&backend, b"zz"), Err(Error::ReadOnly)); assert_eq!(table.cursor(3), Ok(0));
    backend.fail.set(false); assert_eq!(io.write(&backend, b"zz"), Ok(2)); assert_eq!(table.cursor(3), Ok(8));
    assert_eq!(io.seek(&backend, -2, SeekFrom::Current), Ok(6));
    assert_eq!(table.read(&backend, 3, &mut out), Ok(2)); assert_eq!(&out, b"zz");
}

#[test]
fn persisted_stat_reports_sparse_allocation_and_real_ownership() {
    use aluminos_libc_native_runtime::activation::{StatPolicy,Principal};
    let policy=StatPolicy{volumes: &[aluminos_libc_native_runtime::activation::StorageDevice { storage: 2, device: 91 }],principal:Principal{uid:12,gid:34},block_size:4096,
        read_mode:0o444,write_mode:0o222,execute_mode:0o111,diagnostic_device:92};
    let time=Timestamp{seconds:1,nanos:0};
    let mut m=Metadata{object:18,storage:2,kind:FileKind::Regular,length:1024*1024*1024,links:1,
        stored:Some(StoredMetadata{created:None,owner:1001,group:1002,mode:0o6750,allocated_sectors:8}),
        permissions:Permissions{read:false,write:false,execute:false},accessed:time,modified:time,changed:time};
    let stat=policy.convert(m).unwrap();
    assert_eq!((stat.uid,stat.gid,stat.mode,stat.blocks,stat.size),(1001,1002,0o106750,8,1024*1024*1024));
    m.stored.as_mut().unwrap().allocated_sectors=u64::MAX;
    assert!(matches!(policy.convert(m),Err(Error::Overflow)));
    m.stored.as_mut().unwrap().allocated_sectors=0;
    m.stored.as_mut().unwrap().mode=0x8000;
    assert!(matches!(policy.convert(m),Err(Error::Io)));
}

#[test]
fn pwrite_retains_owner_ignores_append_and_preserves_shared_cursor() {
    let backend=Backend::new();let mut table=Descriptors::<File,4>::default();
    let file=table.open(&backend,b"file",options(),false,false).unwrap();
    table.dup2(file,3,false, |_|{}).unwrap();
    let mut ordinary=[0;3];assert_eq!(table.read(&backend,file,&mut ordinary),Ok(3));
    table.set_flags(file,2|0o2000).unwrap();
    let pinned=table.prepare_pwrite(file,1,2).unwrap();
    assert_eq!(pinned.write(&backend,b"XY"),Ok(2));
    assert_eq!(&*backend.data.borrow(),b"aXYdef");assert_eq!(table.cursor(3),Ok(3));
    assert!(matches!(table.prepare_pwrite(file,-1,2),Err(Error::Invalid)));
    assert!(matches!(table.prepare_pwrite(file,i64::MAX,1),Err(Error::Overflow)));
    assert_eq!(pinned.write(&backend,b"X"),Err(Error::Invalid));
    table.close(file, |_|{}).unwrap();table.close(3, |_|{}).unwrap();assert_eq!(backend.files.get(),0);
    let replacement=table.open(&backend,b"/dir",options(),false,false).unwrap();assert_eq!(replacement,file);
    assert_eq!(pinned.write(&backend,b"YZ"),Ok(2));assert_eq!(table.cursor(replacement),Ok(0));
    assert_eq!(table.prepare_pwrite(replacement,0,1).unwrap().write(&backend,b"X"),Err(Error::NotSeekable));
    backend.fail.set(true);assert_eq!(pinned.write(&backend,b"QQ"),Err(Error::ReadOnly));
    backend.fail.set(false);drop(pinned);assert_eq!(backend.files.get(),1);
    let mut read=options();read.access=Access::Read;
    let readonly=table.open(&backend,b"file",read,false,false).unwrap();
    assert!(matches!(table.prepare_pwrite(readonly,0,1),Err(Error::BadHandle)));
}

#[test]
fn stat_distinguishes_admitted_volumes_with_equal_inode_numbers(){
    use aluminos_libc_native_runtime::activation::{StatPolicy,StorageDevice,Principal};
    let policy=StatPolicy{volumes:&[StorageDevice{storage:0,device:11},StorageDevice{storage:7,device:29}],
        principal:Principal{uid:1000,gid:1000},block_size:4096,read_mode:0o444,write_mode:0o222,execute_mode:0o111,diagnostic_device:92};
    let time=Timestamp{seconds:1,nanos:0};
    let image=Metadata{object:18,storage:0,kind:FileKind::Regular,length:1,links:1,stored:None,
        permissions:Permissions{read:true,write:false,execute:false},accessed:time,modified:time,changed:time};
    let disk=Metadata{storage:7,stored:Some(StoredMetadata{created:None,owner:17,group:23,mode:0o640,allocated_sectors:8}),..image};
    let a=policy.convert(image).unwrap();let b=policy.convert(disk).unwrap();
    assert_eq!((a.device,a.inode,a.mode,a.uid),(11,18,0o100444,1000));
    assert_eq!((b.device,b.inode,b.mode,b.uid,b.gid,b.blocks),(29,18,0o100640,17,23,8));
    assert_eq!(policy.convert(Metadata{storage:8,..disk}).err(),Some(Error::Unsupported));
    let endpoint=policy.convert(Metadata{kind:FileKind::Null,..image}).unwrap();
    assert_eq!((endpoint.device,endpoint.mode),(0,0o020444));
}

#[test]
fn active_file_pin_does_not_delay_descriptor_close_notification(){
    let b=Backend::new();let mut d=Descriptors::<File,4>::default();
    let fd=d.open(&b,b"/file",options(),false,false).unwrap();
    let pin=d.pin(fd).unwrap();let mut closes=0;
    d.close(fd,|_|closes+=1).unwrap();
    assert_eq!(closes,1);assert_eq!(b.files.get(),0);
    assert_eq!(d.close(fd,|_|closes+=1),Err(Error::BadHandle));
    assert_eq!(closes,1);drop(pin);assert_eq!(b.files.get(),1);
}

#[test]
fn flock_layout_and_signed_ranges(){
    use aluminos_libc_native_runtime::abi::{Flock,lock_range};
    assert_eq!(core::mem::size_of::<Flock>(),32);
    assert_eq!(core::mem::align_of::<Flock>(),8);
    assert_eq!(core::mem::offset_of!(Flock,start),8);
    assert_eq!(core::mem::offset_of!(Flock,length),16);
    assert_eq!(core::mem::offset_of!(Flock,pid),24);
    assert_eq!(lock_range(10,-2,3),Ok((8,3)));
    assert_eq!(lock_range(10,0,-3),Ok((7,3)));
    assert_eq!(lock_range(10,0,0),Ok((10,0)));
    assert_eq!(lock_range(0,-1,1),Err(Error::Invalid));
    assert_eq!(lock_range(0,0,-1),Err(Error::Invalid));
    assert_eq!(lock_range(0,i64::MAX,2),Err(Error::Overflow));
    assert_eq!(lock_range(u64::MAX,0,0),Err(Error::Overflow));
    assert_eq!(lock_range(i64::MAX as u64,1,-1),Err(Error::Overflow));
    assert_eq!(lock_range(0,i64::MAX,1),Ok((i64::MAX as u64,1)));
}

#[test]
fn immutable_kind_is_cached_but_seek_end_and_stat_observe_live_size() {
    let backend=Backend::new();let mut table=Descriptors::<File,4>::default();
    let fd=table.open(&backend,b"file",options(),false,false).unwrap();
    assert_eq!(backend.metadata_calls.get(),0); // Opening adds no metadata RPC.
    assert_eq!(table.seek(&backend,fd,2,SeekFrom::Start),Ok(2));
    assert_eq!(backend.metadata_calls.get(),0);
    table.dup2(fd,3,false, |_|{}).unwrap();
    assert_eq!(table.seek(&backend,3,1,SeekFrom::Current),Ok(3));
    assert_eq!(table.seek(&backend,fd,0,SeekFrom::Start),Ok(0));
    let mut out=[0;2];assert_eq!(table.pread(&backend,3,0,&mut out),Ok(2));
    assert_eq!(table.prepare_pwrite(fd,1,2).unwrap().write(&backend,b"XY"),Ok(2));
    assert_eq!(backend.metadata_calls.get(),0);
    assert_eq!(backend.kind_calls.get(),1); // Aliases share immutable type.
    backend.data.borrow_mut().resize(9,0);
    assert_eq!(table.seek(&backend,fd,0,SeekFrom::End),Ok(9));
    assert_eq!(backend.metadata_calls.get(),1);
    assert_eq!(table.metadata(&backend,fd).unwrap().length,9);
    assert_eq!(backend.metadata_calls.get(),2);
}
