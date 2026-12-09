use aluminos_block::{BlockDevice,Completion,Error as IoError,Geometry};
use aluminos_ext4::{ReadInode,Error};
use std::{cell::RefCell,rc::Rc,fs::File,io::{Read,Seek,SeekFrom}};
// Disk delays every submitted read once. A bounded inode poll may consume a
// ready stage and poll its successor, but returns on that first pending result.
#[derive(Default)]
struct Trace { requests:Vec<(u64,u32)>, polls:usize,last_buffer:usize,fail:bool,immediate:bool,excess_capacity:bool }
struct Disk {file:File,trace:Rc<RefCell<Trace>>,pending:Option<(u64,u32)>,delay:bool,corrupt_request:usize}
impl BlockDevice for Disk {
    fn geometry(&self)->Geometry {Geometry {sectors:self.file.metadata().unwrap().len()/512,read_only:true}}
    fn queue_depth(&self)->usize {4}
    fn max_transfer_sectors(&self)->u32 {128}
    fn supports_flush(&self)->bool {true}
    fn try_read(&mut self,sector:u64,count:u32)->Result<(),IoError> {
        assert!(self.pending.is_none());self.pending=Some((sector,count));self.delay=!self.trace.borrow().immediate;
        self.trace.borrow_mut().requests.push((sector,count));Ok(())
    }
    fn try_write(&mut self,_:u64,_:&[u8])->Result<(),IoError> {panic!("read-only admission wrote")}
    fn try_flush(&mut self)->Result<(),IoError> {panic!("read-only admission flushed")}
    fn poll(&mut self)->Result<Option<Completion>,IoError> {
        self.trace.borrow_mut().polls+=1;
        if self.trace.borrow().fail {return Err(IoError::Device);}
        if self.delay {self.delay=false;return Ok(None);}
        let (sector,count)=self.pending.take().unwrap();
        let length=count as usize*512;
        let mut data=Vec::with_capacity(length+if self.trace.borrow().excess_capacity{4096}else{0});data.resize(length,0);
        self.file.seek(SeekFrom::Start(sector*512)).unwrap();self.file.read_exact(&mut data).unwrap();
        if self.trace.borrow().requests.len()==self.corrupt_request {data.fill(0);}
        if self.corrupt_request==usize::MAX-1 && self.trace.borrow().requests.len()==7 {
            assert_eq!(u32::from_be_bytes(data[40..44].try_into().unwrap()),0);
            data[28..32].copy_from_slice(&1u32.to_be_bytes());
        }
        if self.corrupt_request==usize::MAX && self.trace.borrow().requests.len()==11 {
            // Forge a valid-checksummed file inode pointing into the journal.
            // Both inodes are in this fixture's first inode-table page.
            let journal=7*256;
            assert_eq!(u16::from_le_bytes(data[journal+46..journal+48].try_into().unwrap()),0);
            let physical=u32::from_le_bytes(data[journal+60..journal+64].try_into().unwrap());
            let file=11*256;let root=file+40;
            data[root..root+60].fill(0);
            data[root..root+2].copy_from_slice(&0xf30au16.to_le_bytes());
            data[root+2..root+4].copy_from_slice(&1u16.to_le_bytes());
            data[root+4..root+6].copy_from_slice(&4u16.to_le_bytes());
            data[root+16..root+18].copy_from_slice(&17u16.to_le_bytes());
            data[root+20..root+24].copy_from_slice(&physical.to_le_bytes());
            let mut uuid=[0;16];self.file.seek(SeekFrom::Start(1024+104)).unwrap();self.file.read_exact(&mut uuid).unwrap();
            let seed=crc32c(crc32c(crc32c(!0,&uuid),&12u32.to_le_bytes()),&data[file+100..file+104]);
            data[file+124..file+126].fill(0);data[file+130..file+132].fill(0);
            let checksum=crc32c(seed,&data[file..file+256]);
            data[file+124..file+126].copy_from_slice(&(checksum as u16).to_le_bytes());
            data[file+130..file+132].copy_from_slice(&((checksum>>16) as u16).to_le_bytes());
            unsafe extern "C" {
                fn aluminos_ext4_inode_view(superblock:*const u8,len:usize,capacity:u64,number:u32,raw:*const u8,raw_len:usize,output:*mut u64)->i32;
            }
            let mut superblock=[0;1024];self.file.seek(SeekFrom::Start(1024)).unwrap();self.file.read_exact(&mut superblock).unwrap();
            let mut output=[0;2];
            // SAFETY: live exact-size input buffers and exclusive two-u64 output.
            assert_eq!(unsafe {aluminos_ext4_inode_view(superblock.as_ptr(),1024,self.file.metadata().unwrap().len(),12,data[file..file+256].as_ptr(),256,output.as_mut_ptr())},0,
                "forged fixture must pass inode checksum validation before testing journal exclusion");
        }
        self.trace.borrow_mut().last_buffer=data.as_ptr() as usize;
        Ok(Some(Completion::Read {sector,data:data.into()}))
    }
}
fn setup(corrupt_request:usize)->(Disk,Rc<RefCell<Trace>>) {
    let file=File::open(std::env::var_os("ALUMINOS_EXT4_TEST_IMAGE").unwrap()).unwrap();
    let trace=Rc::new(RefCell::new(Trace::default()));
    (Disk {file,trace:trace.clone(),pending:None,delay:false,corrupt_request},trace)
}
#[test]
fn real_allocated_inode_is_read_through_four_asynchronous_stages() {
    // Fresh e2fsprogs fixture creates extent-probe as inode 12; no production
    // code relies on this fixture identity.
    for (number,kind,size) in [(2,0x4000,4096),(12,0x8000,69632)] {
        let (disk,trace)=setup(0);let mut op=ReadInode::start(disk,number).unwrap();
        let mut result=None;
        for expected_polls in [1,2,2,2,1] {
            let before=trace.borrow().polls;
            result=op.poll().unwrap();
            // At most one pending poll per call: ready work can advance, but
            // no pending device completion is immediately polled again.
            assert_eq!(trace.borrow().polls,before+expected_polls);
        }
        let inode=result.unwrap();assert_eq!(inode.number,number);assert_eq!(inode.mode&0xf000,kind);assert_eq!(inode.size,size);
        assert_eq!(trace.borrow().requests.len(),4);
        assert!(matches!(op.poll(),Err(Error::State)));
        assert_eq!(trace.borrow().polls,8);
    }
}
#[test]
fn corruption_at_each_stage_prevents_later_io_and_handle_publication() {
    for bad in 1..=4 {
        let (disk,trace)=setup(bad);let mut op=ReadInode::start(disk,12).unwrap();
        loop {
            match op.poll() {Ok(None)=>{},Ok(Some(_))=>panic!("corrupt inode accepted"),Err(Error::Corrupt)=>break,other=>panic!("{other:?}")}
        }
        assert_eq!(trace.borrow().requests.len(),bad);
        let polls=trace.borrow().polls;assert!(matches!(op.poll(),Err(Error::State)));assert_eq!(trace.borrow().polls,polls);
    }
}
#[test]
fn unallocated_inode_is_rejected_before_reading_its_table_entry() {
    let (disk,trace)=setup(0);let mut op=ReadInode::start(disk,17).unwrap();
    loop {match op.poll() {Ok(None)=>{},Err(Error::NotFound)=>break,other=>panic!("{other:?}")}}
    assert_eq!(trace.borrow().requests.len(),3);
}

#[test]
fn all_metadata_zones_are_excluded_before_data_io() {
    use aluminos_ext4::InspectLayout;
    let (disk,trace)=setup(0);let mut op=InspectLayout::start(disk).unwrap();
    let ranges=loop {if let Some(ranges)=op.poll().unwrap() {break ranges;}};
    assert_eq!(trace.borrow().requests,vec![(2,2),(8,8)]);
    assert!(!ranges.permits_data(0,1));assert!(!ranges.permits_data(1,1));
    assert!(!ranges.permits_data(u64::MAX,2));assert!(!ranges.permits_data(32768,1));
    let mut file=File::open(std::env::var_os("ALUMINOS_EXT4_TEST_IMAGE").unwrap()).unwrap();
    file.seek(SeekFrom::Start(4096)).unwrap();let mut group=[0;64];file.read_exact(&mut group).unwrap();
    for offset in [0,4,8] {
        let block=u32::from_le_bytes(group[offset..offset+4].try_into().unwrap()) as u64;
        assert!(!ranges.permits_data(block,1));
        assert!(!ranges.permits_data(block-1,2));
    }
    assert!(ranges.permits_data(32767,1));
}

#[test]
fn flex_group_layout_includes_sparse_backup_superblocks() {
    let (mut disk,trace)=setup(0);
    disk.file=File::open(std::env::var_os("ALUMINOS_EXT4_LAYOUT_IMAGE").unwrap()).unwrap();
    let mut op=aluminos_ext4::InspectLayout::start(disk).unwrap();
    let ranges=loop {if let Some(ranges)=op.poll().unwrap(){break ranges;}};
    // Eight group descriptors share one page; each page is read only once.
    assert_eq!(trace.borrow().requests,vec![(2,2),(8,8)]);
    for group in [0,1,3,5,7] {
        assert!(!ranges.permits_data(group*32768,1));
        assert!(!ranges.permits_data(group*32768+1,1));
    }
    assert!(ranges.permits_data(2*32768,1));
    assert!(ranges.permits_data(4*32768,1));
}

#[test]
fn sparse_file_bytes_flow_through_native_io_without_repeated_metadata_reads() {
    use aluminos_ext4::{InspectFile,FileEvent};
    let (disk,trace)=setup(0);let mut op=InspectFile::start(disk,12).unwrap();
    let mut bytes=vec![];let mut ended=false;
    for _ in 0..100 {
        let polls=trace.borrow().polls;
        match op.poll().unwrap() {
            Some(FileEvent::Chunk{offset,bytes:chunk})=>{assert_eq!(offset,bytes.len() as u64);bytes.extend_from_slice(&chunk);},
            Some(FileEvent::End)=>{ended=true;break;},None=>{},
        }
        assert!(trace.borrow().polls<=polls+2);
    }
    assert!(ended);assert_eq!(bytes.len(),17*4096);
    for block in 0..17 {assert_eq!(&bytes[block*4096..(block+1)*4096],&vec![if block%2==0 {65+block as u8} else {0};4096]);}
    // layout(2), journal inode(4), journal header(1), file inode(4), one leaf, nine data blocks.
    // Journal data extents are reserved without reading their contents.
    assert_eq!(trace.borrow().requests.len(),21);
}

#[test]
fn corrupt_external_extent_never_reaches_data_reads() {
    use aluminos_ext4::{InspectFile,FileEvent};
    let (disk,trace)=setup(12);let mut op=InspectFile::start(disk,12).unwrap();
    for _ in 0..50 {
        match op.poll() {
            Ok(None)=>{},Err(Error::Corrupt)=>{
                assert_eq!(trace.borrow().requests.len(),12);
                let polls=trace.borrow().polls;
                assert!(matches!(op.poll(),Err(Error::State)));
                assert_eq!(trace.borrow().polls,polls);return;
            },Ok(Some(FileEvent::Chunk{..}))=>panic!("unverified tree exposed bytes"),other=>panic!("{other:?}"),
        }
    }
    panic!("operation did not terminate");
}

fn crc32c(mut crc:u32,bytes:&[u8])->u32 {
    for &byte in bytes {crc^=u32::from(byte);for _ in 0..8 {crc=(crc>>1)^if crc&1!=0 {0x82f63b78} else {0};}}
    crc
}
#[test]
fn valid_checksum_cannot_authorize_file_alias_into_journal() {
    use aluminos_ext4::InspectFile;
    let (disk,trace)=setup(usize::MAX);let mut op=InspectFile::start(disk,12).unwrap();
    for _ in 0..100 {
        match op.poll() {
            Ok(None)=>{},Err(Error::Corrupt)=>{
                assert_eq!(trace.borrow().requests.len(),11);
                assert!(matches!(op.poll(),Err(Error::State)));return;
            },other=>panic!("journal bytes escaped: {other:?}"),
        }
    }
    panic!("unterminated journal alias check");
}

#[test]
fn nonempty_journal_requires_recovery_before_file_inode_io() {
    use aluminos_ext4::InspectFile;
    let (disk,trace)=setup(usize::MAX-1);let mut op=InspectFile::start(disk,12).unwrap();
    for _ in 0..100 {
        match op.poll() {
            Ok(None)=>{},Err(Error::RecoveryRequired)=>{
                assert_eq!(trace.borrow().requests.len(),7);
                assert!(matches!(op.poll(),Err(Error::State)));return;
            },other=>panic!("dirty journal admitted: {other:?}"),
        }
    }
    panic!("unterminated journal admission");
}

#[test]
fn directory_lookup_uses_verified_inode_and_blocks_and_is_terminal() {
    use aluminos_ext4::InspectDirectory;
    for (name,wanted) in [(b".".as_slice(),Ok(2)),(b"..",Ok(2)),(b"extent-probe",Ok(12)),(b"missing",Err(Error::NotFound))] {
        let (disk,trace)=setup(0);
        let mut op=InspectDirectory::start(disk,2,name).unwrap();
        let mut result=None;
        for _ in 0..100 {
            let before=trace.borrow().polls;
            let poll=op.poll();assert!(trace.borrow().polls<=before+2);
            match poll {Ok(None)=>{},Ok(Some(n))=>{result=Some(Ok(n));break;},Err(e)=>{result=Some(Err(e));break;}}
        }
        assert_eq!(result,Some(wanted));assert_eq!(op.poll(),Err(Error::State));
        assert_eq!(trace.borrow().requests.len(),12);
    }
    let (disk,trace)=setup(12);
    let mut op=InspectDirectory::start(disk,2,b".").unwrap();
    let mut result=Ok(None);
    for _ in 0..100 {result=op.poll();if result.is_err(){break;}}
    assert_eq!(result,Err(Error::Corrupt));assert_eq!(trace.borrow().requests.len(),12);
    assert_eq!(op.poll(),Err(Error::State));
    let (disk,trace)=setup(0);
    assert!(matches!(InspectDirectory::start(disk,2,b"a/b"),Err(Error::Unsupported)));
    assert!(trace.borrow().requests.is_empty());
}

#[test]
fn directory_match_opens_on_same_device_without_repeating_volume_admission() {
    use aluminos_ext4::{InspectDirectory,FileEvent};
    let (disk,trace)=setup(0);
    let mut lookup=InspectDirectory::start(disk,2,b"extent-probe").unwrap();
    let mut matched=false;
    for _ in 0..100 {
        if let Some(number)=lookup.poll().unwrap(){assert_eq!(number,12);matched=true;break;}
    }
    assert!(matched);
    let mut file=lookup.open_file().unwrap();
    let mut content=Vec::new();let mut ended=false;
    for _ in 0..200 {
        let before=trace.borrow().polls;
        let event=file.poll().unwrap();assert!(trace.borrow().polls<=before+2);
        match event {
            Some(FileEvent::Chunk{offset,bytes})=>{assert_eq!(offset,content.len() as u64);content.extend_from_slice(&bytes);},
            Some(FileEvent::End)=>{ended=true;break;},None=>{},
        }
    }
    assert!(ended);assert_eq!(content.len(),17*4096);
    for (i,&byte) in content.iter().enumerate(){let block=i/4096;assert_eq!(byte,if block%2==0 {65+block as u8} else {0});}
    assert_eq!(trace.borrow().requests.len(),26);
    assert!(matches!(file.poll(),Err(Error::State)));
    let (disk,_)=setup(0);
    let lookup=InspectDirectory::start(disk,2,b"extent-probe").unwrap();
    assert!(matches!(lookup.open_file(),Err(Error::State)));
    let (disk,_)=setup(12);
    let mut lookup=InspectDirectory::start(disk,2,b"extent-probe").unwrap();
    for _ in 0..100 {if lookup.poll().is_err(){break;}}
    assert!(matches!(lookup.open_file(),Err(Error::State)));
}

#[test]
fn canonical_paths_traverse_multiple_directory_blocks_without_readmitting_volume() {
    use aluminos_ext4::{InspectPath,FileEvent};
    for path in ["/extent-probe","/lost+found/nested"] {
        let (disk,trace)=setup(0);let mut op=InspectPath::start(disk,path).unwrap();
        let mut bytes=Vec::new();let mut ended=false;
        for _ in 0..300 {
            let before=trace.borrow().polls;let event=op.poll().unwrap();
            assert!(trace.borrow().polls<=before+2);
            match event {Some(FileEvent::Chunk{offset,bytes:chunk})=>{assert_eq!(offset,bytes.len() as u64);bytes.extend_from_slice(&chunk);},Some(FileEvent::End)=>{ended=true;break;},None=>{}}
        }
        assert!(ended);assert_eq!(bytes.len(),17*4096);
        for (i,b) in bytes.into_iter().enumerate(){let block=i/4096;assert_eq!(b,if block%2==0 {65+block as u8} else {0});}
        assert!(matches!(op.poll(),Err(Error::State)));
        // Only the initial journal admission and per-inode superblock reads.
        assert_eq!(trace.borrow().requests.iter().filter(|&&(lba,n)|lba==2&&n==2).count(),if path=="/extent-probe" {4} else {5});
    }
    for path in ["", "/", "relative", "/a/", "/a//b", "/./a", "/a/../b", "/a\0b"] {
        let (disk,trace)=setup(0);assert!(matches!(InspectPath::start(disk,path),Err(Error::Unsupported)));
        assert!(trace.borrow().requests.is_empty());
    }
    for (path,wanted) in [("/lost+found/absent",Error::NotFound),("/extent-probe/child",Error::NotDirectory)] {
        let (disk,_)=setup(0);let mut op=InspectPath::start(disk,path).unwrap();let mut found=false;
        for _ in 0..300 {match op.poll(){Ok(None)=>{},Err(e)=>{assert_eq!(e,wanted);found=true;break;},other=>panic!("{other:?}")}}
        assert!(found);assert!(matches!(op.poll(),Err(Error::State)));
    }
}

fn recovery_setup(corrupt_request:usize)->(Disk,Rc<RefCell<Trace>>) {
    let (mut disk,trace)=setup(corrupt_request);
    disk.file=File::open(std::env::var_os("ALUMINOS_EXT4_RECOVERY_IMAGE").unwrap()).unwrap();(disk,trace)
}
#[test]
fn dirty_journal_capture_preserves_marker_and_batches_native_reads() {
    use aluminos_ext4::InspectJournal;
    let (disk,trace)=recovery_setup(0);let mut op=InspectJournal::start(disk).unwrap();
    let mut captured=None;
    for _ in 0..10000 {
        let before=trace.borrow().polls;
        if let Some(image)=op.poll().unwrap(){captured=Some(image);break;}
        assert!(trace.borrow().polls<=before+2);
    }
    let image=captured.expect("bounded capture completed");
    let expected=std::fs::read(std::env::var_os("ALUMINOS_EXT4_RECOVERY_JOURNAL").unwrap()).unwrap();
    assert_eq!(image.bytes(),expected);
    assert_eq!(image.parameters()[3..6],[1,7,17]);
    assert_ne!(u32::from_le_bytes(image.original_superblock()[96..100].try_into().unwrap())&4,0);
    let requests=&trace.borrow().requests;
    let first=requests[6].0/8;
    assert!(!image.permits_file_data(first,1));
    assert!(!image.permits_file_data(first+1,1));
    assert!(requests[7..].iter().any(|&(_,count)|count==128));
    assert!(requests.len()<expected.len()/4096/8);
    assert!(matches!(op.poll(),Err(Error::State)));
    let (disk,_)=recovery_setup(0);let mut normal=aluminos_ext4::Probe::start(disk).unwrap();
    assert!(normal.poll().unwrap().is_none());assert!(matches!(normal.poll(),Err(Error::Unsupported)));
}
#[test]
fn recovery_metadata_corruption_stops_before_journal_capture() {
    use aluminos_ext4::InspectJournal;
    for bad in 1..=7 {
        let (disk,trace)=recovery_setup(bad);let mut op=InspectJournal::start(disk).unwrap();let mut failed=false;
        for _ in 0..100 {
            match op.poll(){Ok(None)=>{},Err(_)=>{failed=true;break;},Ok(Some(_))=>panic!("corrupt recovery accepted")}
        }
        assert!(failed);assert_eq!(trace.borrow().requests.len(),bad);
        assert!(matches!(op.poll(),Err(Error::State)));
    }
}

fn open_handle()->(aluminos_ext4::ReadHandle<Disk>,Rc<RefCell<Trace>>) {
    let (disk,trace)=setup(0);
    let mut op=aluminos_ext4::OpenPath::start(disk,"/extent-probe").unwrap();
    for _ in 0..10000 {
        let before=trace.borrow().polls;
        if let Some(handle)=op.poll().unwrap() {
            assert!(matches!(op.poll(),Err(Error::State)));
            return (handle,trace);
        }
        assert!(trace.borrow().polls<=before+2);
    }
    panic!("open did not terminate")
}
fn handle_read(handle:&mut aluminos_ext4::ReadHandle<Disk>,trace:&Rc<RefCell<Trace>>,offset:u64,len:usize)->Vec<u8> {
    handle.read_at(offset,len).unwrap();
    for _ in 0..1000 {
        let before=trace.borrow().polls;
        let result=handle.poll_read().unwrap();
        assert!(trace.borrow().polls<=before+2);
        if let Some(bytes)=result {return bytes.into_vec().unwrap();}
    }
    panic!("read did not terminate")
}
#[test]
fn open_inode_supports_positional_sparse_reads_without_repeating_admission() {
    let (mut handle,trace)=open_handle();assert_eq!(handle.inode_number(),12);assert_eq!(handle.len(),69632);
    let expected:Vec<u8>=(0..17).flat_map(|i|vec![if i%2==0 {65+i}else{0};4096]).collect();
    let after_open=trace.borrow().requests.len();
    for (offset,length) in [(4090,20),(16380,8192),(0,13),(65536,8192),(8192,65536),(1,65536),(0,aluminos_ext4::MAX_READ_BYTES),(137,aluminos_ext4::MAX_READ_BYTES)] {
        let end=(offset+length).min(expected.len());
        assert_eq!(handle_read(&mut handle,&trace,offset as u64,length),expected[offset..end]);
    }
    // No super/GDT/bitmap/inode requests after open; only file nodes/data.
    assert!(trace.borrow().requests[after_open..].iter().all(|&(_,count)|count==8));
    let before=trace.borrow().requests.len();
    assert_eq!(handle_read(&mut handle,&trace,0,1),vec![b'A']);
    assert_eq!(handle_read(&mut handle,&trace,8192,1),vec![b'C']);
    // External extent leaf is retained, so each call needs only a data read.
    assert_eq!(trace.borrow().requests.len()-before,2);
    let before=trace.borrow().polls;
    for (offset,length) in [(69632,1),(u64::MAX,65536),(0,0)] {
        assert!(handle_read(&mut handle,&trace,offset,length).is_empty());
    }
    assert_eq!(trace.borrow().polls,before);
}
#[test]
fn open_handle_rejects_busy_requests_and_poisoned_io_without_losing_ownership() {
    let (mut handle,trace)=open_handle();
    assert!(matches!(handle.read_at(0,aluminos_ext4::MAX_READ_BYTES+1),Err(Error::Unsupported)));
    assert!(matches!(handle.poll_read(),Err(Error::State)));
    handle.read_at(0,10).unwrap();
    assert!(matches!(handle.read_at(8192,3),Err(Error::State)));
    let mut actual=None;
    for _ in 0..1000 {if let Some(bytes)=handle.poll_read().unwrap(){actual=Some(bytes);break;}}
    assert_eq!(actual.unwrap(),vec![b'A';10]);
    handle.read_at(8192,10).unwrap();assert!(handle.poll_read().unwrap().is_none());
    trace.borrow_mut().fail=true;
    assert!(matches!(handle.poll_read(),Err(Error::Io(IoError::Device))));
    let polls=trace.borrow().polls;
    assert!(matches!(handle.read_at(0,1),Err(Error::State)));
    assert!(matches!(handle.poll_read(),Err(Error::State)));
    assert_eq!(trace.borrow().polls,polls);
}

fn session_poll(session:&mut aluminos_ext4::ReadSession<Disk>,trace:&Rc<RefCell<Trace>>)->aluminos_ext4::SessionEvent {
    for _ in 0..1000 {
        let before=trace.borrow().polls;let event=session.poll().unwrap();assert!(trace.borrow().polls<=before+2);
        if let Some(event)=event{return event;}
    }
    panic!("session did not complete")
}
#[test]
fn multiple_inode_handles_share_one_device_and_keep_separate_extent_caches() {
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (handle,trace)=open_handle();let (session,first)=ReadSession::from_handle(handle).unwrap();
    let session=match session.release(){Err(session)=>session,Ok(_)=>panic!("released with open handle")};
    let mut session=session;
    let before=trace.borrow().requests.len();
    session.open_inode(13).unwrap();
    let SessionEvent::Opened(second,opened)=session_poll(&mut session,&trace) else {panic!("open event")};
    assert_eq!(opened,session.metadata(second).unwrap());
    // A new inode requires four metadata reads, not another journal/layout scan.
    assert_eq!(trace.borrow().requests.len()-before,4);
    assert_ne!(first,second);assert_eq!(session.len(first).unwrap(),69632);assert_eq!(session.len(second).unwrap(),69632);
    for id in [first,second,first,second] {
        let before=trace.borrow().requests.len();
        session.read_at(id,8192,7).unwrap();
        assert!(matches!(session.close(id),Err(Error::State)));
        assert!(matches!(session.open_inode(12),Err(Error::State)));
        let SessionEvent::Read(bytes)=session_poll(&mut session,&trace) else {panic!("read event")};
        assert_eq!(bytes,vec![b'C';7]);
        assert!(trace.borrow().requests.len()-before<=2);
    }
    let before=trace.borrow().requests.len();
    for id in [first,second] {
        session.read_at(id,0,1).unwrap();
        let SessionEvent::Read(bytes)=session_poll(&mut session,&trace) else {panic!("read event")};
        assert_eq!(bytes,vec![b'A']);
    }
    assert_eq!(trace.borrow().requests.len()-before,2);
    session.close(first).unwrap();assert!(session.len(first).is_err());
    session.open_inode(12).unwrap();let SessionEvent::Opened(reopened,_)=session_poll(&mut session,&trace) else {panic!("open event")};
    assert_ne!(reopened,first);assert!(session.read_at(first,0,1).is_err());
    session.close(second).unwrap();session.close(reopened).unwrap();
    assert!(session.release().is_ok());
}
#[test]
fn session_rejects_foreign_handles_and_poisoned_device_without_extra_io() {
    use aluminos_ext4::ReadSession;
    let (a,trace)=open_handle();let (b,_)=open_handle();
    let (mut session,local)=ReadSession::from_handle(a).unwrap();
    let (_other,foreign)=ReadSession::from_handle(b).unwrap();
    let before=trace.borrow().requests.len();
    assert!(session.read_at(foreign,0,1).is_err());assert!(session.close(foreign).is_err());
    assert!(matches!(session.open_inode(0),Err(Error::NotFound)));
    assert!(matches!(session.open_inode(8),Err(Error::Unsupported)));
    assert_eq!(trace.borrow().requests.len(),before);
    session.read_at(local,0,1).unwrap();assert!(session.poll().unwrap().is_none());
    trace.borrow_mut().fail=true;
    assert!(matches!(session.poll(),Err(Error::Io(IoError::Device))));
    let polls=trace.borrow().polls;
    assert!(session.read_at(local,8192,1).is_err());assert!(session.open_inode(13).is_err());
    assert!(session.poll().is_err());assert!(session.release().is_err());
    assert_eq!(trace.borrow().polls,polls);
}

#[test]
fn session_handle_capacity_is_bounded_and_closed_slots_are_reusable() {
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (handle,trace)=open_handle();let (mut session,first)=ReadSession::from_handle(handle).unwrap();
    let mut ids=vec![first];
    for _ in 1..4096 {
        session.open_inode(12).unwrap();
        let SessionEvent::Opened(id,_)=session_poll(&mut session,&trace) else {panic!("open")};ids.push(id);
    }
    let reads=trace.borrow().requests.len();
    assert!(matches!(session.open_inode(12),Err(Error::Io(IoError::Resources))));
    assert_eq!(trace.borrow().requests.len(),reads);
    let stale=ids.pop().unwrap();session.close(stale).unwrap();
    session.open_inode(12).unwrap();
    let SessionEvent::Opened(new,_)=session_poll(&mut session,&trace) else {panic!("open")};
    assert_ne!(new,stale);assert!(session.len(stale).is_err());
    for id in ids {session.close(id).unwrap();}
    session.close(new).unwrap();assert!(session.release().is_ok());
}

#[test]
fn session_path_lookup_reuses_admission_and_keeps_existing_handles_after_misses() {
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (handle,trace)=open_handle();let (mut session,first)=ReadSession::from_handle(handle).unwrap();
    let before=trace.borrow().requests.len();
    session.open_path("/lost+found/nested").unwrap();
    let SessionEvent::Opened(nested,_)=session_poll(&mut session,&trace) else {panic!("open path")};
    // Three inodes (root, lost+found, file), four reads each; directory blocks
    // add data reads, but there must be no journal-inode/header admission.
    let super_reads=trace.borrow().requests[before..].iter().filter(|&&(sector,count)|sector==2&&count==2).count();
    assert_eq!(super_reads,3);
    for path in ["/missing","/lost+found/missing","/extent-probe/child","/lost+found"] {
        session.open_path(path).unwrap();
        let mut refused=false;
        for _ in 0..1000 {
            match session.poll() {
                Ok(None)=>{},
                Err(error) if error==match path{"/extent-probe/child"=>Error::NotDirectory,"/lost+found"=>Error::Unsupported,_=>Error::NotFound}=>{refused=true;break;},
                Err(error)=>panic!("unexpected {error:?}"),
                Ok(Some(_))=>panic!("opened non-file"),
            }
        }
        assert!(refused);
        session.read_at(first,0,4).unwrap();
        let SessionEvent::Read(bytes)=session_poll(&mut session,&trace) else {panic!("read after miss")};
        assert_eq!(bytes,vec![b'A';4]);
    }
    let before=trace.borrow().requests.len();
    for path in ["","/","relative","//file","/lost+found/../extent-probe","/extent-probe/"] {
        assert!(session.open_path(path).is_err());
    }
    assert_eq!(trace.borrow().requests.len(),before);
    session.read_at(nested,8192,3).unwrap();
    let SessionEvent::Read(bytes)=session_poll(&mut session,&trace) else {panic!("read nested")};
    assert_eq!(bytes,vec![b'C';3]);
    session.close(first).unwrap();session.close(nested).unwrap();assert!(session.release().is_ok());
}

#[test]
fn clean_volume_mount_publishes_empty_session_then_opens_paths() {
    use aluminos_ext4::{ReadMount,SessionEvent};
    let (disk,trace)=setup(0);let mut mount=ReadMount::start(disk).unwrap();let mut session=None;
    for _ in 0..1000 {
        if let Some(done)=mount.poll().unwrap(){session=Some(done);break;}
    }
    assert!(matches!(mount.poll(),Err(Error::State)));
    let mut session=session.unwrap();let mut ids=Vec::new();
    for path in ["/extent-probe","/lost+found/nested"] {
        session.open_path(path).unwrap();
        let SessionEvent::Opened(id,_)=session_poll(&mut session,&trace) else {panic!("open")};
        ids.push(id);
        session.read_at(id,0,5).unwrap();
        let SessionEvent::Read(bytes)=session_poll(&mut session,&trace) else {panic!("read")};
        assert_eq!(bytes,vec![b'A';5]);
    }
    for id in ids {session.close(id).unwrap();}
    assert!(session.release().is_ok());
}

#[test]
fn read_mount_never_publishes_dirty_or_corrupt_admission() {
    for stage in 1..=11 {
        let (disk,_)=setup(stage);let mut mount=aluminos_ext4::ReadMount::start(disk).unwrap();
        let mut rejected=false;
        for _ in 0..1000 {
            match mount.poll(){Ok(None)=>{},Err(_)=>{rejected=true;break;},Ok(Some(_))=>panic!("corrupt mount published at read {stage}")}
        }
        assert!(rejected);
    }
    let (mut disk,_)=setup(0);
    disk.file=File::open(std::env::var_os("ALUMINOS_EXT4_RECOVERY_IMAGE").unwrap()).unwrap();
    let mut mount=aluminos_ext4::ReadMount::start(disk).unwrap();
    let mut rejected=false;
    for _ in 0..1000 {
        match mount.poll(){Ok(None)=>{},Err(_)=>{rejected=true;break;},Ok(Some(_))=>panic!("dirty mount published")}
    }
    assert!(rejected);
}

#[test]
fn ready_inode_stages_finish_without_intermediate_scheduler_turns() {
    let (disk,trace)=setup(0);trace.borrow_mut().immediate=true;
    let mut op=ReadInode::start(disk,12).unwrap();
    let inode=op.poll().unwrap().expect("four ready stages complete in one call");
    assert_eq!((inode.number,inode.size),(12,69632));
    assert_eq!(trace.borrow().requests.len(),4);
    assert_eq!(trace.borrow().polls,4);
    assert!(matches!(op.poll(),Err(Error::State)));
    assert_eq!(trace.borrow().polls,4);
}

#[test]
fn immediate_corruption_stops_before_the_next_stage() {
    for bad in 1..=4 {
        let (disk,trace)=setup(bad);trace.borrow_mut().immediate=true;
        let mut op=ReadInode::start(disk,12).unwrap();
        assert!(matches!(op.poll(),Err(Error::Corrupt)));
        assert_eq!(trace.borrow().requests.len(),bad);
        assert_eq!(trace.borrow().polls,bad);
        assert!(matches!(op.poll(),Err(Error::State)));
        assert_eq!(trace.borrow().polls,bad);
    }
}

#[test]
fn ready_file_data_completes_without_artificial_scheduler_turn() {
    let (mut handle,trace)=open_handle();
    trace.borrow_mut().immediate=true;
    handle.read_at(0,4096).unwrap();
    let before=trace.borrow().polls;
    assert_eq!(handle.poll_read().unwrap(),Some(vec![b'A';4096].into()));
    // At most the external extent leaf and its data, both immediately ready.
    assert!(trace.borrow().polls<=before+2);
}

#[test]
fn pending_file_data_is_not_busy_polled() {
    let (mut handle,trace)=open_handle();
    handle.read_at(0,4096).unwrap();
    let before=trace.borrow().polls;
    assert!(handle.poll_read().unwrap().is_none());
    assert_eq!(trace.borrow().polls,before+1);
    // Completing a node can submit data, but stops on its first pending poll.
    let before=trace.borrow().polls;
    let result=handle.poll_read().unwrap();
    assert!(trace.borrow().polls<=before+2);
    if result.is_none() {assert_eq!(handle.poll_read().unwrap(),Some(vec![b'A';4096].into()));}
}

#[test]
fn ready_path_resolution_consumes_phase_transitions_without_empty_turns() {
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (handle,trace)=open_handle();let (mut session,first)=ReadSession::from_handle(handle).unwrap();
    trace.borrow_mut().immediate=true;
    session.open_path("/lost+found/nested").unwrap();
    let mut opened=None;
    // One root block and four lost+found blocks still each get a bounded
    // scan turn; phase transitions must not add further empty turns.
    for _ in 0..6 {
        let polls=trace.borrow().polls;let result=session.poll().unwrap();
        assert!(trace.borrow().polls<=polls+32);
        if let Some(SessionEvent::Opened(file,_))=result {opened=Some(file);break}
    }
    session.close(opened.expect("ready nested lookup must not yield for phase changes")).unwrap();
    session.close(first).unwrap();
}
#[test]
fn path_resolution_returns_on_first_pending_device_poll() {
    use aluminos_ext4::ReadSession;
    let (handle,trace)=open_handle();let (mut session,_)=ReadSession::from_handle(handle).unwrap();
    session.open_path("/lost+found/nested").unwrap();
    let polls=trace.borrow().polls;assert!(session.poll().unwrap().is_none());
    assert_eq!(trace.borrow().polls,polls+1);
}

#[test]
fn cached_directory_miss_consumes_ready_end_without_extra_owner_turn() {
    use aluminos_ext4::ReadSession;
    let (handle,trace)=open_handle();
    let (mut session,_)=ReadSession::from_handle(handle).unwrap();
    trace.borrow_mut().immediate=true;
    session.open_path("/missing").unwrap();
    assert!(matches!(session.poll(),Err(Error::NotFound)));
    // A warm negative lookup needs no device observation, even on a delayed backend.
    trace.borrow_mut().immediate=false;
    session.open_path("/missing").unwrap();
    let before=trace.borrow().polls;
    assert!(matches!(session.poll(),Err(Error::NotFound)));
    assert_eq!(trace.borrow().polls,before);
}

#[test]
fn single_completion_transfers_owned_read_buffer() {
    let (mut handle,trace)=open_handle();
    for (offset,length) in [(0,4096),(17,100),(0,1),(8192,4096),(0,4095),(65537,8192)] {
        handle.read_at(offset,length).unwrap();
        let bytes=(0..1000).find_map(|_|handle.poll_read().unwrap()).expect("read");
        assert_eq!(bytes.as_ptr() as usize,trace.borrow().last_buffer+offset as usize%4096,
            "partial completion must retain its owned allocation");
        assert!(bytes.capacity()<=(offset as usize%4096+length).div_ceil(4096)*4096,
            "response must fit admitted backing charge");
        assert_eq!(bytes.len(),length.min((handle.len()-offset) as usize));
        assert!(bytes.iter().all(|b|*b==if offset>=65536{b'Q'}else if offset>=8192{b'C'}else{b'A'}));
    }
}

#[test]
fn cached_file_reads_share_payload_but_short_replies_remain_bounded() {
    let (disk,trace)=setup(0);
    let cache=aluminos_block::cache::Cache::with_limits(disk,65536,1024*1024).ok().unwrap();
    let mut op=aluminos_ext4::OpenPath::start(cache,"/extent-probe").unwrap();
    let mut handle=(0..10000).find_map(|_|op.poll().unwrap()).expect("open");
    handle.read_at(0,4096).unwrap();
    let first=(0..10000).find_map(|_|handle.poll_read().unwrap()).expect("first read");
    let requests=trace.borrow().requests.len();
    handle.read_at(0,4096).unwrap();
    let second=(0..10000).find_map(|_|handle.poll_read().unwrap()).expect("cache hit");
    assert_eq!(first.as_ptr(),second.as_ptr());
    assert_eq!(trace.borrow().requests.len(),requests);
    handle.read_at(17,100).unwrap();
    let short=(0..10000).find_map(|_|handle.poll_read().unwrap()).expect("short hit");
    assert_eq!(short.as_ref(),&[b'A';100]);assert_eq!(short.capacity(),4096);
    assert_eq!(short.as_ptr(),first.as_ptr().wrapping_add(17));
    let mut private=second.into_vec().unwrap();private.fill(0);
    assert_eq!(first.as_ref(),&[b'A';4096]);
    drop(handle);drop(op);
    assert_eq!(first.as_ref(),&[b'A';4096]);
}

#[test]
fn small_read_does_not_retain_oversized_completion_backing(){
    let (mut handle,trace)=open_handle();trace.borrow_mut().excess_capacity=true;
    handle.read_at(0,1).unwrap();
    let bytes=(0..1000).find_map(|_|handle.poll_read().unwrap()).expect("read");
    assert_eq!(bytes.as_ref(),b"A");assert!(bytes.capacity()<=4096);
    assert_ne!(bytes.as_ptr() as usize,trace.borrow().last_buffer);
}

#[test]
fn volume_space_bytes_reports_real_superblock_capacity_and_free_bytes() {
    let (disk, _trace) = setup(0);
    let mut mount = aluminos_ext4::ReadMount::start(disk).unwrap();
    let session = (0..10000).find_map(|_| mount.poll().unwrap()).expect("mount");
    let (total, free) = session.volume_space_bytes();
    assert_eq!(total, 32768 * 4096);
    assert!(free > 0 && free < total, "unexpected free bytes: {free} / {total}");
}
