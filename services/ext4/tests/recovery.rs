use aluminos_block::{BlockDevice,Completion,Error as Io,Geometry};
use aluminos_ext4::{InspectJournal,JournalImage,Error};
use std::{cell::RefCell,rc::Rc,collections::BTreeMap,fs::File,io::{Read,Seek,SeekFrom}};
#[derive(Default,Clone)]
struct State {usb_transfer:bool,watch_read:Option<Vec<u8>>,watched_read_completed:bool,read_depth:usize,wait_arms:usize,wait_ready:bool,wait_fail:bool,hold_reads:bool,read_completions:usize,peak_reads:usize,large_transfers:bool,fua:bool,fua_writes:usize,volatile:BTreeMap<u64,Vec<u8>>,stable:BTreeMap<u64,Vec<u8>>,writes:usize,flushes:usize,polls:usize,fail_read:bool,fail_write:bool,fail_flush:bool,wrong_identity:bool,self_target:bool,primary:u8,two_blocks:bool,completed:Vec<u64>,read_counts:Vec<u32>,write_log:Vec<(u64,usize)>,bad_read_identity:bool,bad_read_length:bool,header:Option<(u64,u32)>}
enum Request {Read(u64,u32),Write(u64,Vec<u8>),WriteFua(u64,Vec<u8>),Flush}
// Ready inode stages may consume a completion and poll the next read. The
// delayed device still forces return before a second pending poll; mutation
// write/flush boundaries are unchanged for the power-cut snapshots below.
struct Disk {file:File,state:Rc<RefCell<State>>,queue:Vec<Request>,delay:bool,reads:usize,readonly:bool,flush:bool}
fn crc(mut c:u32,bytes:&[u8])->u32 {for &b in bytes {c^=u32::from(b);for _ in 0..8 {c=(c>>1)^if c&1!=0 {0x82f63b78}else{0};}}c}
// Keep overlapping completed writes coherent: a later whole-block write
// supersedes an earlier 1024-byte superblock write, independent of map key
// ordering. Both representations may remain, but their shared bytes agree.
fn persist(map:&mut BTreeMap<u64,Vec<u8>>,sector:u64,bytes:Vec<u8>) {
    for (&start,old) in map.iter_mut() {
        let a=(start*512).max(sector*512);let b=(start*512+old.len() as u64).min(sector*512+bytes.len() as u64);
        if a<b {old[(a-start*512) as usize..(b-start*512) as usize].copy_from_slice(&bytes[(a-sector*512) as usize..(b-sector*512) as usize]);}
    }
    if map.get(&sector).is_none_or(|old| old.len() <= bytes.len()) {
        map.insert(sector,bytes);
    }
}
fn merge_writes(map:&mut BTreeMap<u64,Vec<u8>>,writes:BTreeMap<u64,Vec<u8>>) {
    for (sector,bytes) in writes {persist(map,sector,bytes);}
}
impl BlockDevice for Disk {
    fn prepare_wait(&mut self)->Result<bool,Io> {
        let mut state=self.state.borrow_mut();state.wait_arms+=1;
        if state.wait_fail{return Err(Io::Device)}
        Ok(state.wait_ready || self.queue.is_empty())
    }
    fn geometry(&self)->Geometry {Geometry{sectors:self.file.metadata().unwrap().len()/512,read_only:self.readonly}}
    fn queue_depth(&self)->usize {let n=self.state.borrow().read_depth;if n==0{4}else{n}}
    fn max_transfer_sectors(&self)->u32 {if self.state.borrow().usb_transfer {8} else if self.state.borrow().large_transfers{2048}else{128}}
    fn supports_flush(&self)->bool {self.flush}
    fn supports_fua(&self)->bool {self.state.borrow().fua}
    fn try_read(&mut self,sector:u64,count:u32)->Result<(),Io> {assert!(self.queue.iter().all(|r|match r{Request::Read(s,n)=>*s>=sector+u64::from(count)||sector>=*s+u64::from(*n),Request::Write(s,b)|Request::WriteFua(s,b)=>*s>=sector+u64::from(count)||sector>=*s+(b.len()/512) as u64,Request::Flush=>true}),"overlapping transport read");self.reads+=1;self.state.borrow_mut().read_counts.push(count);self.queue.push(Request::Read(sector,count));let count=self.queue.iter().filter(|r|matches!(r,Request::Read(..))).count();assert!(count<=4);let mut state=self.state.borrow_mut();state.peak_reads=state.peak_reads.max(count);drop(state);self.delay=true;Ok(())}
    fn try_write(&mut self,sector:u64,bytes:&[u8])->Result<(),Io> {
        assert!(!self.readonly);assert!(self.queue.iter().filter(|r|!matches!(r,Request::Read(..))).count()<self.queue_depth());
        assert!(bytes.len()==1024||(bytes.len()>=4096&&bytes.len()%4096==0&&(bytes.len()/512) as u32<=self.max_transfer_sectors()));
        {let mut s=self.state.borrow_mut();s.writes+=1;s.write_log.push((sector,bytes.len()));}
        self.queue.push(Request::Write(sector,bytes.to_vec()));self.delay=true;Ok(())
    }
    fn try_write_fua(&mut self,sector:u64,bytes:&[u8])->Result<(),Io> {
        if !self.supports_fua(){return Err(Io::Unsupported);}
        assert!(!self.readonly);assert!(self.queue.iter().filter(|r|!matches!(r,Request::Read(..))).count()<self.queue_depth());
        assert!(bytes.len()==1024||(bytes.len()>=4096&&bytes.len()%4096==0&&(bytes.len()/512) as u32<=self.max_transfer_sectors()));
        {let mut s=self.state.borrow_mut();s.writes+=1;s.fua_writes+=1;s.write_log.push((sector,bytes.len()));}
        self.queue.push(Request::WriteFua(sector,bytes.to_vec()));self.delay=true;Ok(())
    }
    fn try_flush(&mut self)->Result<(),Io> {assert!(self.flush);assert!(self.queue.iter().all(|r|matches!(r,Request::Read(..))));{let mut s=self.state.borrow_mut();s.flushes+=1;s.write_log.push((u64::MAX,0));}self.queue.push(Request::Flush);self.delay=true;Ok(())}
    fn poll(&mut self)->Result<Option<Completion>,Io> {
        self.state.borrow_mut().polls+=1;
        if self.state.borrow().hold_reads && self.queue.iter().any(|r|matches!(r,Request::Read(..))){return Ok(None)}
        if self.delay {self.delay=false;return Ok(None);}
        if self.queue.is_empty() {return Ok(None);}
        let pick=self.queue.iter().rposition(|r|matches!(r,Request::Read(..))).unwrap_or(self.queue.len()-1);
        let request=self.queue.remove(pick);
        match request {
            Request::Read(sector,count)=>{
                if self.state.borrow().fail_read {return Err(Io::Device);}
                let mut bytes=vec![0;count as usize*512];self.file.seek(SeekFrom::Start(sector*512)).unwrap();self.file.read_exact(&mut bytes).unwrap();
                let mut state=self.state.borrow_mut();state.read_completions+=1;
                // A reboot sees stable writes; a live reader sees volatile writes
                // too. Overlay intersections, including the 1024-byte superblock.
                for (&start,data) in state.stable.iter().chain(state.volatile.iter()) {
                    let a=(sector*512).max(start*512);let b=((sector+u64::from(count))*512).min(start*512+data.len() as u64);
                    if a<b {bytes[(a-sector*512) as usize..(b-sector*512) as usize].copy_from_slice(&data[(a-start*512) as usize..(b-start*512) as usize]);}
                }
                if self.reads==7 {state.header=Some((sector/8,crc(!0,&bytes[48..64])));}
                if state.primary!=0 {if let Some((header,seed))=state.header {
                    let descriptor=(header+1)*8;
                    if sector<=descriptor&&descriptor+16<=sector+u64::from(count) {
                        let start=((descriptor-sector)*512) as usize;
                        let mut payload=vec![0;4096];self.file.seek(SeekFrom::Start(0)).unwrap();self.file.read_exact(&mut payload).unwrap();
                        let sb=&mut payload[1024..2048];sb[48..52].copy_from_slice(&123456u32.to_le_bytes());
                        if state.primary==3 {sb[104]^=1;}
                        if state.primary==4 {sb[96]&=!4;}
                        let sum=crc(!0,&sb[..1020]);sb[1020..1024].copy_from_slice(&sum.to_le_bytes());
                        if state.primary==2 {sb[1020]^=1;}
                        let checksum=crc(crc(seed,&7u32.to_be_bytes()),&payload);
                        bytes[start+4096..start+8192].copy_from_slice(&payload);
                        let data=&mut bytes[start..start+4096];data[12..16].fill(0);data[24..28].copy_from_slice(&checksum.to_be_bytes());
                        data[4092..4096].fill(0);let sum=crc(seed,data);data[4092..4096].copy_from_slice(&sum.to_be_bytes());
                    }
                }}
                if state.two_blocks {if let Some((header,seed))=state.header {
                    let descriptor=(header+1)*8;
                    if sector<=descriptor&&descriptor+32<=sector+u64::from(count) {
                        let start=((descriptor-sector)*512) as usize;
                        // Extend this model transaction to two payload blocks.
                        // It is never written to a host image or real filesystem.
                        bytes.copy_within(start+8192..start+12288,start+12288);
                        bytes.copy_within(start+4096..start+8192,start+8192);
                        let data=&mut bytes[start..start+4096];
                        let target=u32::from_be_bytes(data[12..16].try_into().unwrap());
                        let checksum=u32::from_be_bytes(data[24..28].try_into().unwrap());
                        data[16..20].copy_from_slice(&0u32.to_be_bytes());
                        data[44..48].copy_from_slice(&(target+1).to_be_bytes());
                        data[48..52].copy_from_slice(&10u32.to_be_bytes());
                        data[52..56].fill(0);data[56..60].copy_from_slice(&checksum.to_be_bytes());
                        data[4092..4096].fill(0);let sum=crc(seed,data);data[4092..4096].copy_from_slice(&sum.to_be_bytes());
                    }
                }}
                if state.self_target {if let Some((header,seed))=state.header {
                    let descriptor=(header+1)*8;
                    if sector<=descriptor&&descriptor+8<=sector+u64::from(count) {
                        let start=((descriptor-sector)*512) as usize;let data=&mut bytes[start..start+4096];
                        data[12..16].copy_from_slice(&(header as u32).to_be_bytes());data[4092..4096].fill(0);
                        let checksum=crc(seed,data);data[4092..4096].copy_from_slice(&checksum.to_be_bytes());
                    }
                }}
                if count>8 && state.bad_read_length {bytes.pop();}
                state.watched_read_completed = state.watch_read.as_ref().is_some_and(|wanted| bytes.starts_with(wanted));
                let actual_sector=sector+if count>8 && state.bad_read_identity {8} else {0};
                Ok(Some(Completion::Read{sector:actual_sector,data:bytes.into()}))
            },
            Request::Write(sector,bytes)=>{
                let mut state=self.state.borrow_mut();if state.fail_write {return Err(Io::Device);}
                let sectors=bytes.len() as u32/512;
                state.completed.push(sector);persist(&mut state.volatile,sector,bytes);
                Ok(Some(Completion::Write{sector:sector+if state.wrong_identity{8}else{0},sectors}))
            },
            Request::WriteFua(sector,bytes)=>{
                let mut state=self.state.borrow_mut();if state.fail_write {return Err(Io::Device);}
                let sectors=bytes.len() as u32/512;
                state.completed.push(sector);
                // FUA persists this write directly to stable storage without flushing other volatile writes.
                persist(&mut state.stable,sector,bytes);
                Ok(Some(Completion::Write{sector:sector+if state.wrong_identity{8}else{0},sectors}))
            },
            Request::Flush=>{
                let mut state=self.state.borrow_mut();if state.fail_flush {return Err(Io::Device);}
                let pending=std::mem::take(&mut state.volatile);merge_writes(&mut state.stable,pending);Ok(Some(Completion::Flush))
            },
        }
    }
}
fn setup()->(Disk,Rc<RefCell<State>>) {
    let state=Rc::new(RefCell::new(State::default()));
    let file=File::open(std::env::var_os("ALUMINOS_EXT4_RECOVERY_IMAGE").unwrap()).unwrap();
    (Disk{file,state:state.clone(),queue:Vec::new(),delay:false,reads:0,readonly:false,flush:true},state)
}
fn capture(disk:Disk)->JournalImage<Disk> {
    let mut op=InspectJournal::start(disk).unwrap();
    for _ in 0..10000 {if let Some(image)=op.poll().unwrap(){return image;}}
    panic!("capture did not terminate")
}
#[test]
fn replay_durability_requires_flush_completion_and_preserves_dirty_marker() {
    let (disk,state)=setup();let image=capture(disk);let plan=image.plan(8).unwrap();
    assert_eq!(plan.block_count(),1);assert_eq!(state.borrow().writes,0);
    let mut writer=plan.apply().unwrap();let mut done=false;
    for _ in 0..100 {
        let before=state.borrow().polls;let result=writer.poll().unwrap();assert!(state.borrow().polls<=before+1);
        if let Some(durable)=result {
            assert_eq!(durable.replayed_blocks(),1);assert_ne!(u32::from_le_bytes(durable.recovery_superblock()[96..100].try_into().unwrap())&4,0);done=true;break;
        }
        assert!(state.borrow().stable.is_empty(),"not durable before flush completion");
    }
    assert!(done);assert_eq!(state.borrow().flushes,1);
    assert_eq!(state.borrow().stable.len(),1);assert!(state.borrow().stable.values().all(|bytes|bytes==&vec![b'R';4096]));
    assert!(matches!(writer.poll(),Err(Error::State)));
}
#[test]
fn replay_io_errors_never_publish_durability_or_clear_recovery_marker() {
    for stage in 0..3 {
        let (disk,state)=setup();let plan=capture(disk).plan(8).unwrap();
        {let mut s=state.borrow_mut();s.fail_write=stage==0;s.fail_flush=stage==1;s.wrong_identity=stage==2;}
        let mut writer=plan.apply().unwrap();let mut failed=false;
        for _ in 0..100 {match writer.poll(){Ok(None)=>{},Err(_)=>{failed=true;break;},Ok(Some(_))=>panic!("failed IO acknowledged")}}
        assert!(failed);assert!(state.borrow().stable.is_empty());assert_eq!(state.borrow().flushes,usize::from(stage==1));
        let polls=state.borrow().polls;assert!(matches!(writer.poll(),Err(Error::State)));assert_eq!(state.borrow().polls,polls);
    }
}
#[test]
fn readonly_missing_flush_and_journal_self_targets_are_rejected_before_writes() {
    for mode in 0..3 {
        let (mut disk,state)=setup();disk.readonly=mode==0;disk.flush=mode!=1;state.borrow_mut().self_target=mode==2;
        let plan=capture(disk).plan(8);
        if mode==2 {assert!(matches!(plan,Err(Error::Corrupt)));}
        else {assert!(plan.unwrap().apply().is_err());}
        assert_eq!(state.borrow().writes,0);assert_eq!(state.borrow().flushes,0);
    }
}

#[test]
fn replay_acquires_reversed_completions_before_submitting_the_barrier() {
    let (disk,state)=setup();state.borrow_mut().two_blocks=true;
    let plan=capture(disk).plan(8).unwrap();assert_eq!(plan.block_count(),2);
    let mut writer=plan.apply().unwrap();let mut done=false;
    for _ in 0..100 {
        if let Some(result)=writer.poll().unwrap(){assert_eq!(result.replayed_blocks(),2);done=true;break;}
        if state.borrow().completed.len()<2 {assert_eq!(state.borrow().flushes,0);}
    }
    assert!(done);let state=state.borrow();
    assert_eq!(state.completed.len(),2);assert!(state.completed[0]>state.completed[1]);
    assert_eq!(state.stable.len(),2);assert_eq!(state.flushes,1);
}

fn durable(disk:Disk)->aluminos_ext4::ReplayDurable<Disk> {
    // Namespace transactions may span separate parent/child inode pages and
    // an extent-tree block. Keep a finite budget for these larger transactions.
    let mut writer=capture(disk).plan(64).unwrap().apply().unwrap();
    for _ in 0..1024 {if let Some(done)=writer.poll().unwrap(){return done;}}
    panic!("replay did not finish")
}
fn read_recovered(disk:Disk) {read_recovered_first(disk,b'R');}
fn read_recovered_first(disk:Disk,first:u8) {read_recovered_pair(disk,first,b'C');}
fn read_recovered_pair(disk:Disk,first:u8,second:u8) {
    let mut reader=aluminos_ext4::InspectPath::start(disk,"/extent-probe").unwrap();
    let mut content=Vec::new();
    for _ in 0..10000 {
        match reader.poll().unwrap() {
            Some(aluminos_ext4::FileEvent::Chunk{offset,bytes})=>{assert_eq!(offset,content.len() as u64);content.extend_from_slice(&bytes);},
            Some(aluminos_ext4::FileEvent::End)=>{
                let mut expected:Vec<u8>=(0..17).flat_map(|i|vec![if i%2==0 {65+i}else{0};4096]).collect();
                expected[..4096].fill(first);expected[8192..12288].fill(second);assert!(content==expected,"whole recovered file mismatch (first byte {:?}, expected {first})",content.first());return;
            },
            None=>{},
        }
    }
    panic!("recovered file did not finish")
}
#[test]
fn recovery_finalization_orders_both_metadata_barriers_then_readmits_file() {
    let (disk,state)=setup();let done=durable(disk);
    let journal_sector=state.borrow().header.unwrap().0*8;
    let mut finalizer=done.finish().unwrap();let mut recovered=None;
    for _ in 0..100 {
        let result=finalizer.poll().unwrap();let s=state.borrow();
        if s.writes>=3 {assert!(s.stable.contains_key(&journal_sector));assert!(s.flushes>=2);}
        if !s.stable.contains_key(&journal_sector) {assert!(!s.volatile.contains_key(&2));assert!(!s.stable.contains_key(&2));}
        if let Some(done)=result {assert_eq!(s.flushes,3);assert!(s.volatile.is_empty());recovered=Some(done);break;}
    }
    let disk=recovered.expect("finalization completed").into_device();
    {let s=state.borrow();assert_eq!(s.stable[&journal_sector][28..32],[0;4]);assert_eq!(s.stable[&2][96]&4,0);}
    assert!(matches!(finalizer.poll(),Err(Error::State)));
    read_recovered(disk);
}
#[test]
fn every_finalization_io_failure_is_terminal_and_preserves_barrier_order() {
    for target in 0..4 {
        let (disk,state)=setup();let mut op=durable(disk).finish().unwrap();
        let mut failed=false;
        for _ in 0..100 {
            {let mut s=state.borrow_mut();
                s.fail_write=target==0 || (target==2&&s.writes>=3);
                s.fail_flush=(target==1&&s.flushes>=2)||(target==3&&s.flushes>=3);
            }
            match op.poll(){Ok(None)=>{},Err(_)=>{failed=true;break;},Ok(Some(_))=>panic!("failed finalization acknowledged")}
        }
        assert!(failed);assert!(!state.borrow().stable.contains_key(&2));
        if target<2 {assert_eq!(state.borrow().writes,2);}
        let polls=state.borrow().polls;assert!(matches!(op.poll(),Err(Error::State)));assert_eq!(state.borrow().polls,polls);
    }
}
#[test]
fn power_cut_at_every_finalization_poll_restarts_without_losing_replayed_data() {
    let (disk,state)=setup();let mut op=durable(disk).finish().unwrap();let mut snapshots=Vec::new();
    snapshots.push(state.borrow().stable.clone());
    for _ in 0..100 {
        let done=op.poll().unwrap().is_some();
        snapshots.push(state.borrow().stable.clone());
        // A drive can persist volatile data before a FLUSH; enumerate that
        // outcome too, while never making an incomplete flush acknowledge.
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());snapshots.push(early);
        if done {break;}
    }
    for stable in snapshots {
        let clean=stable.get(&2).is_some_and(|sb|sb[96]&4==0);
        let (disk,state)=setup();state.borrow_mut().stable=stable;
        if clean {read_recovered(disk);continue;}
        let mut op=durable(disk).finish().unwrap();let mut result=None;
        for _ in 0..100 {if let Some(done)=op.poll().unwrap(){result=Some(done);break;}}
        read_recovered(result.unwrap().into_device());
    }
}

#[test]
fn torn_finalization_metadata_is_rejected_or_recoverable_never_false_clean() {
    let (disk,state)=setup();let mut op=durable(disk).finish().unwrap();let mut cuts=Vec::new();
    for _ in 0..100 {
        let done=op.poll().unwrap().is_some();
        let s=state.borrow();
        for (&sector,new) in &s.volatile {
            let mut file=File::open(std::env::var_os("ALUMINOS_EXT4_RECOVERY_IMAGE").unwrap()).unwrap();
            let mut old=vec![0;new.len()];file.seek(SeekFrom::Start(sector*512)).unwrap();file.read_exact(&mut old).unwrap();
            if let Some(stable)=s.stable.get(&sector){old.copy_from_slice(stable);}
            for length in [1,4,28,32,97,100,252,253,256,260,512,1020,1021,new.len()-1] {
                if length>=new.len(){continue;}
                let mut torn=old.clone();torn[..length].copy_from_slice(&new[..length]);
                let mut stable=s.stable.clone();persist(&mut stable,sector,torn);cuts.push(stable);
            }
        }
        if done {break;}
    }
    assert!(cuts.len()>=28);
    let cases=cuts.len();
    let mut refused=0;let mut recovered=0;
    for stable in cuts {
        // Already acknowledged replay data must survive every metadata tear.
        assert!(stable.values().any(|data|data==&vec![b'R';4096]));
        let clean=stable.get(&2).is_some_and(|sb|sb[96]&4==0);
        let (disk,state)=setup();state.borrow_mut().stable=stable;
        if clean {
            let mut probe=aluminos_ext4::Probe::start(disk).unwrap();
            let mut valid=false;
            for _ in 0..100 {
                match probe.poll() {Ok(None)=>{},Ok(Some(_))=>{valid=true;break;},Err(Error::Corrupt)=>{refused+=1;break;},Err(e)=>panic!("unexpected {e:?}")}
            }
            if valid {let (disk,reopened)=setup();reopened.borrow_mut().stable=state.borrow().stable.clone();read_recovered(disk);recovered+=1;}
        } else {
            let mut capture=InspectJournal::start(disk).unwrap();let mut image=None;
            for _ in 0..10000 {
                match capture.poll(){Ok(None)=>{},Ok(Some(done))=>{image=Some(done);break;},Err(Error::Corrupt)=>{refused+=1;break;},Err(e)=>panic!("unexpected {e:?}")}
            }
            if let Some(image)=image {
                let mut writer=image.plan(8).unwrap().apply().unwrap();let mut durable=None;
                for _ in 0..100 {if let Some(done)=writer.poll().unwrap(){durable=Some(done);break;}}
                let mut finish=durable.unwrap().finish().unwrap();let mut result=None;
                for _ in 0..100 {if let Some(done)=finish.poll().unwrap(){result=Some(done);break;}}
                read_recovered(result.unwrap().into_device());recovered+=1;
            }
        }
    }
    assert!(refused>0 && recovered>0);
    assert_eq!(refused+recovered,cases,"every torn state must terminate");
}

#[test]
fn power_cut_with_lost_or_partial_replay_writes_replays_from_unchanged_journal() {
    let (disk,state)=setup();let mut writer=capture(disk).plan(8).unwrap().apply().unwrap();let mut snapshots=Vec::new();
    for _ in 0..100 {
        let done=writer.poll().unwrap().is_some();
        let s=state.borrow();snapshots.push(s.stable.clone());
        for (&sector,new) in &s.volatile {
            let mut file=File::open(std::env::var_os("ALUMINOS_EXT4_RECOVERY_IMAGE").unwrap()).unwrap();
            let mut old=vec![0;new.len()];file.seek(SeekFrom::Start(sector*512)).unwrap();file.read_exact(&mut old).unwrap();
            for length in [1,512,1024,2048,4095,4096] {
                let mut torn=old.clone();torn[..length].copy_from_slice(&new[..length]);
                let mut stable=s.stable.clone();persist(&mut stable,sector,torn);snapshots.push(stable);
            }
        }
        if done {break;}
    }
    assert!(snapshots.len()>6);
    for stable in snapshots {
        let (disk,state)=setup();state.borrow_mut().stable=stable;
        let mut finish=durable(disk).finish().unwrap();let mut result=None;
        for _ in 0..100 {if let Some(done)=finish.poll().unwrap(){result=Some(done);break;}}
        read_recovered(result.unwrap().into_device());
    }
}

#[test]
fn replayed_primary_superblock_is_validated_and_survives_finalization() {
    for mode in 1..=4 {
        let (disk,state)=setup();state.borrow_mut().primary=mode;
        let plan=capture(disk).plan(8);
        if mode!=1 {
            assert!(matches!(plan,Err(Error::Corrupt|Error::Unsupported)));
            assert_eq!(state.borrow().writes,0);continue;
        }
        let mut writer=plan.unwrap().apply().unwrap();let mut done=None;
        for _ in 0..100 {if let Some(result)=writer.poll().unwrap(){done=Some(result);break;}}
        assert!(state.borrow().stable.contains_key(&0));
        let durable=done.unwrap();
        assert_eq!(u32::from_le_bytes(durable.recovery_superblock()[48..52].try_into().unwrap()),123456);
        let mut finish=durable.finish().unwrap();let mut result=None;
        for _ in 0..100 {if let Some(done)=finish.poll().unwrap(){result=Some(done);break;}}
        assert_eq!(u32::from_le_bytes(state.borrow().stable[&2][48..52].try_into().unwrap()),123456);
        read_recovered_first(result.unwrap().into_device(),b'A');
    }
}

fn clean_disk(disk:Disk)->Disk {
    let mut finish=durable(disk).finish().unwrap();
    for _ in 0..100 {if let Some(done)=finish.poll().unwrap(){return done.into_device();}}
    panic!("clean recovery timeout")
}
fn open_writer(disk:Disk)->aluminos_ext4::WriteJournal<Disk> {
    let mut open=aluminos_ext4::OpenJournal::start(disk).unwrap();
    for _ in 0..10000 {if let Some(done)=open.poll().unwrap(){return done;}}
    panic!("writer admission timeout")
}
fn commit_setup()->(aluminos_ext4::Commit<Disk>,Rc<RefCell<State>>,u64,usize) {
    let (disk,state)=setup();let disk=clean_disk(disk);
    let target=*state.borrow().stable.iter().find(|(_,bytes)|bytes==&&vec![b'R';4096]).unwrap().0;
    let flushes=state.borrow().flushes;
    let writer=open_writer(disk);
    let block=aluminos_ext4::journal::JournalBlock{block:target/8,bytes:[b'S';4096]};
    let commit=writer.commit(&[block],200,0).unwrap();
    (commit,state,target,flushes)
}
#[test]
fn commit_ack_requires_all_barriers_then_checkpoint_updates_home_block() {
    let (mut commit,state,target,base)=commit_setup();let mut committed=None;
    let header=state.borrow().header.unwrap().0*8;
    for _ in 0..100 {
        let polls=state.borrow().polls;let result=commit.poll().unwrap();
        assert!(state.borrow().polls<=polls+2);
        let s=state.borrow();assert_eq!(s.stable[&target],vec![b'R';4096],"no early home write");
        if s.volatile.keys().any(|&sector|sector>=header&&sector<=header+24) {
            assert_ne!(s.stable[&2][96]&4,0);
        }
        if s.volatile.contains_key(&(header+24)) {
            assert_ne!(u32::from_be_bytes(s.stable[&header][28..32].try_into().unwrap()),0);
            assert!(s.stable.contains_key(&(header+8)) && s.stable.contains_key(&(header+16)));
        }
        if let Some(done)=result {
            assert_eq!(s.flushes-base,3);assert!(s.volatile.is_empty());committed=Some(done);break;
        }
    }
    let mut checkpoint=committed.unwrap().checkpoint().unwrap();let mut durable=None;
    for _ in 0..100 {if let Some(done)=checkpoint.poll().unwrap(){durable=Some(done);break;}}
    assert_eq!(state.borrow().stable[&target],vec![b'S';4096]);
    let mut finish=durable.unwrap().finish().unwrap();let mut recovered=None;
    for _ in 0..100 {if let Some(done)=finish.poll().unwrap(){recovered=Some(done);break;}}
    read_recovered_first(recovered.unwrap().into_device(),b'S');
    assert!(matches!(commit.poll(),Err(Error::State)));
}
#[test]
fn every_commit_flush_error_refuses_acknowledgement_and_never_checkpoints() {
    for flush in 1..=3 {
        let (mut commit,state,target,base)=commit_setup();let mut failed=false;
        for _ in 0..100 {
            if state.borrow().flushes>=base+flush {state.borrow_mut().fail_flush=true;}
            match commit.poll(){Ok(None)=>{},Err(_)=>{failed=true;break;},Ok(Some(_))=>panic!("failed flush acknowledged")}
        }
        assert!(failed);assert_eq!(state.borrow().stable[&target],vec![b'R';4096]);
        let polls=state.borrow().polls;assert!(matches!(commit.poll(),Err(Error::State)));assert_eq!(state.borrow().polls,polls);
    }
}
#[test]
fn power_cuts_through_commit_preserve_acknowledged_transactions() {
    let (mut commit,state,home_sector,_)=commit_setup();let mut snapshots=Vec::new();
    for _ in 0..100 {
        let acknowledged=commit.poll().unwrap().is_some();
        snapshots.push((state.borrow().stable.clone(),acknowledged));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());snapshots.push((early,acknowledged));
        if acknowledged{break;}
    }
    let mut acknowledged_cases=0;
    for (stable,acknowledged) in snapshots {
        let clean=stable[&2][96]&4==0;
        let (disk,state)=setup();state.borrow_mut().stable=stable;
        if clean {assert!(!acknowledged);read_recovered_first(disk,b'R');continue;}
        let mut capture=InspectJournal::start(disk).unwrap();let mut image=None;
        for _ in 0..10000 {if let Some(done)=capture.poll().unwrap(){image=Some(done);break;}}
        let mut replay=image.unwrap().plan(8).unwrap().apply().unwrap();let mut done=None;
        for _ in 0..100 {if let Some(result)=replay.poll().unwrap(){done=Some(result);break;}}
        let mut finish=done.unwrap().finish().unwrap();let mut recovered=None;
        for _ in 0..100 {if let Some(result)=finish.poll().unwrap(){recovered=Some(result);break;}}
        let target=state.borrow().stable[&home_sector][0];
        if acknowledged {assert_eq!(target,b'S');acknowledged_cases+=1;}
        assert!(matches!(target,b'R'|b'S'));
        read_recovered_first(recovered.unwrap().into_device(),target);
    }
    assert!(acknowledged_cases>0);
}

#[test]
fn multi_block_commit_is_atomic_after_every_power_cut() {
    use aluminos_ext4::journal::JournalBlock;
    let (disk,state)=setup();let disk=clean_disk(disk);
    let first=*state.borrow().stable.iter().find(|(_,bytes)|bytes==&&vec![b'R';4096]).unwrap().0;
    let path=std::env::var_os("ALUMINOS_EXT4_RECOVERY_IMAGE").unwrap();
    let query=std::process::Command::new("debugfs").args(["-R","bmap /extent-probe 2"]).arg(path).output().unwrap();
    assert!(query.status.success());
    let second=String::from_utf8(query.stdout).unwrap().trim().parse::<u64>().unwrap()*8;
    let mut commit=open_writer(disk).commit(&[JournalBlock{block:first/8,bytes:[b'S';4096]},JournalBlock{block:second/8,bytes:[b'T';4096]}],200,0).unwrap();
    let mut snapshots=Vec::new();let mut ack_count=0;
    for _ in 0..100 {
        let ack=commit.poll().unwrap().is_some();
        snapshots.push((state.borrow().stable.clone(),ack));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());snapshots.push((early,ack));
        if ack {break;}
    }
    for (stable,ack) in snapshots {
        let clean=stable[&2][96]&4==0;
        let (disk,state)=setup();state.borrow_mut().stable=stable;
        if clean {assert!(!ack);read_recovered_pair(disk,b'R',b'C');continue;}
        let disk=clean_disk(disk);
        let a=state.borrow().stable[&first][0];
        let b=state.borrow().stable.get(&second).map_or(b'C',|bytes|bytes[0]);
        assert!(matches!((a,b),(b'R',b'C')|(b'S',b'T')),"partially recovered transaction");
        if ack {assert_eq!((a,b),(b'S',b'T'));ack_count+=1;}
        read_recovered_pair(disk,a,b);
    }
    assert!(ack_count>0);
}
#[test]
fn commit_write_errors_and_wrong_completions_poison_without_home_writes() {
    for stage in 1..=6 {
        let (mut commit,state,target,_)=commit_setup();
        let initial=state.borrow().writes;let mut failed=false;
        for _ in 0..100 {
            if state.borrow().writes>=initial+stage.min(5) {
                if stage==6 {state.borrow_mut().wrong_identity=true;}else{state.borrow_mut().fail_write=true;}
            }
            match commit.poll(){Ok(None)=>{},Err(_)=>{failed=true;break;},Ok(Some(_))=>panic!("failed write acknowledged")}
        }
        assert!(failed);assert_eq!(state.borrow().stable[&target],vec![b'R';4096]);
        assert!(matches!(commit.poll(),Err(Error::State)));
    }
}

#[test]
fn writer_rejects_protected_destinations_before_publishing_io() {
    use aluminos_ext4::journal::JournalBlock;
    for mode in 0..4 {
        let (disk,state)=setup();let disk=clean_disk(disk);
        let target=match mode {0=>0,1=>state.borrow().header.unwrap().0,2=>disk.geometry().sectors/8,_=>42};
        let writer=open_writer(disk);let before=state.borrow().writes;
        let mut blocks=vec![JournalBlock{block:target,bytes:[0;4096]}];
        if mode==3 {blocks.push(JournalBlock{block:target,bytes:[1;4096]});}
        assert!(writer.commit(&blocks,200,0).is_err());
        assert_eq!(state.borrow().writes,before);
    }
}

fn open_file(disk:Disk)->aluminos_ext4::ReadHandle<Disk> {open_named(disk,"/extent-probe")}
fn open_named(disk:Disk,path:&str)->aluminos_ext4::ReadHandle<Disk> {
    let mut open=aluminos_ext4::OpenPath::start(disk,path).unwrap();
    for _ in 0..10000 {if let Some(file)=open.poll().unwrap(){return file;}}
    panic!("file open timeout")
}
fn read_contents(disk:Disk)->Vec<u8> {read_named(disk,"/extent-probe")}
fn read_named(disk:Disk,path:&str)->Vec<u8> {
    let mut file=open_named(disk,path);let mut bytes=Vec::new();let size=file.len();
    while (bytes.len() as u64)<size {
        file.read_at(bytes.len() as u64,65536).unwrap();let mut chunk=None;
        for _ in 0..10000 {if let Some(done)=file.poll_read().unwrap(){chunk=Some(done);break;}}
        bytes.extend_from_slice(&chunk.expect("read timeout"));
    }
    bytes
}
fn checkpoint(done:aluminos_ext4::Committed<Disk>)->Disk {
    let mut write=done.checkpoint().unwrap();let mut durable=None;
    for _ in 0..1000 {if let Some(done)=write.poll().unwrap(){durable=Some(done);break;}}
    let mut finish=durable.unwrap().finish().unwrap();
    for _ in 0..1000 {if let Some(done)=finish.poll().unwrap(){return done.into_device();}}
    panic!("checkpoint timeout")
}
fn fresh_stable(stable:BTreeMap<u64,Vec<u8>>)->Disk {
    let (disk,state)=setup();state.borrow_mut().stable=stable;disk
}
#[test]
fn positional_overwrite_preserves_neighbors_and_passes_linux_fsck() {
    let (disk,state)=setup();let disk=clean_disk(disk);
    let before=state.borrow().stable.clone();let mut expected=read_contents(fresh_stable(before));
    // Two sequential commits, including the last allocated block. Input is
    // caller-owned and immediately changed to verify immutable submission.
    let mut disk=disk;
    for (offset,length,value) in [(113,2711,b'X'),(16*4096+7,4000,b'Y')] {
        let mut input=vec![value;length];
        let mut overwrite=open_file(disk).overwrite_at(offset,&input,123456789,987654321).unwrap();
        input.fill(b'Z');let mut committed=None;
        for _ in 0..10000 {
            let polls=state.borrow().polls;
            let done=overwrite.poll().unwrap();assert!(state.borrow().polls<=polls+2);
            if done.is_some(){committed=done;break;}
        }
        assert!(matches!(overwrite.poll(),Err(Error::State)));
        disk=checkpoint(committed.expect("overwrite timeout"));
        expected[offset as usize..offset as usize+length].fill(value);
        assert_eq!(read_contents(fresh_stable(state.borrow().stable.clone())),expected);
    }
    drop(disk);
    // Materialize only the owned fixture plus stable device writes; Linux
    // independently checks inode CRC, journal state, allocation and contents.
    let source=std::path::PathBuf::from(std::env::var_os("ALUMINOS_EXT4_RECOVERY_IMAGE").unwrap());
    let output=source.parent().unwrap().join(format!("native-overwrite-{}.raw",std::process::id()));
    copy_image(&source,&output);
    use std::io::Write;
    let mut image=std::fs::OpenOptions::new().write(true).open(&output).unwrap();
    for (&sector,bytes) in &state.borrow().stable {image.seek(SeekFrom::Start(sector*512)).unwrap();image.write_all(bytes).unwrap();}
    image.sync_all().unwrap();drop(image);
    let check=std::process::Command::new("e2fsck").arg("-fn").arg(&output).output().unwrap();
    assert!(check.status.success(),"{} {}",String::from_utf8_lossy(&check.stdout),String::from_utf8_lossy(&check.stderr));
    let cat=std::process::Command::new("debugfs").args(["-R","cat /extent-probe"]).arg(&output).output().unwrap();
    assert!(cat.status.success());assert_eq!(cat.stdout,expected);
    let stat=std::process::Command::new("debugfs").args(["-R","stat /extent-probe"]).arg(&output).output().unwrap();
    let stat=String::from_utf8(stat.stdout).unwrap();
    // Exact seconds and encoded nanoseconds in the independent inode dump.
    assert!(stat.contains("075bcd15:eb79a2c4"),"{stat}");
}
#[test]
fn overwrite_rejects_extension_busy_and_invalid_time_without_writes() {
    for mode in 2..8 {
        let (disk,state)=setup();let disk=clean_disk(disk);let mut file=open_file(disk);
        let writes=state.borrow().writes;
        let (offset,length,seconds,ns)=match mode {
            2=>(file.len()-2,3,123,0),
            3=>(u64::MAX,2,123,0),
            4=>(0,1,123,1_000_000_000),
            5=>(0,1,0x80000000,0),
            6=>{file.read_at(0,1).unwrap();(0,1,123,0)},
            _=>(0,aluminos_ext4::MAX_WRITE_BYTES+1,123,0),
        };
        let result=file.overwrite_at(offset,&vec![b'X';length],seconds,ns);
        match result {
            Err(_)=>{},Ok(mut op)=>{
                let mut failed=false;
                for _ in 0..10000 {match op.poll(){Ok(None)=>{},Err(_)=>{failed=true;break;},Ok(Some(_))=>panic!("unsupported write committed")}}
                assert!(failed);assert!(matches!(op.poll(),Err(Error::State)));
            },
        }
        assert_eq!(state.borrow().writes,writes);
    }
}
#[test]
fn overwrite_data_and_inode_recover_together_at_each_commit_cut() {
    let (disk,state)=setup();let disk=clean_disk(disk);
    let old=state.borrow().stable.clone();let original=read_contents(fresh_stable(old.clone()));
    let mut expected=original.clone();expected[77..3100].fill(b'W');
    let mut overwrite=open_file(disk).overwrite_at(77,&vec![b'W';3023],123456789,987654321).unwrap();
    let base=state.borrow().writes;let mut snapshots=Vec::new();let mut committed=None;
    for _ in 0..10000 {
        let done=overwrite.poll().unwrap();let ack=done.is_some();
        if state.borrow().writes>base {
            snapshots.push((state.borrow().stable.clone(),ack));
            let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());snapshots.push((early,ack));
        }
        if ack {committed=done;break;}
    }
    let final_disk=checkpoint(committed.unwrap());drop(final_disk);
    let final_stable=state.borrow().stable.clone();let mut ack_count=0;
    // Find the inode table page modified by the checkpoint. Its bytes must
    // recover atomically with data, including all neighboring inodes.
    let query=std::process::Command::new("debugfs").args(["-R","imap /extent-probe"])
        .arg(std::env::var_os("ALUMINOS_EXT4_RECOVERY_IMAGE").unwrap()).output().unwrap();
    assert!(query.status.success());
    let mapping=String::from_utf8(query.stdout).unwrap();
    let inode_sector=mapping.split("located at block ").nth(1).unwrap().split(',').next().unwrap().parse::<u64>().unwrap()*8;
    let new_inode=&final_stable[&inode_sector];
    for (stable,ack) in snapshots {
        let clean=stable[&2][96]&4==0;
        let (disk,reboot)=setup();reboot.borrow_mut().stable=stable;
        let disk=if clean {assert!(!ack);disk}else{clean_disk(disk)};
        let actual=read_contents(disk);
        assert!(actual==original||actual==expected,"partially recovered file");
        let changed=actual==expected;
        if changed {assert_eq!(reboot.borrow().stable.get(&inode_sector),Some(new_inode));}
        else {assert_eq!(reboot.borrow().stable.get(&inode_sector),old.get(&inode_sector));}
        if ack {assert!(changed);ack_count+=1;}
    }
    assert!(ack_count>0);
}

fn patch_inode(state:&Rc<RefCell<State>>,mutate:impl FnOnce(&mut [u8]))->(u64,Vec<u8>) {
    patch_named_inode(state,"/extent-probe",12,mutate)
}
fn patch_named_inode(state:&Rc<RefCell<State>>,name:&str,number:u32,mutate:impl FnOnce(&mut [u8]))->(u64,Vec<u8>) {
    let source=std::env::var_os("ALUMINOS_EXT4_RECOVERY_IMAGE").unwrap();
    let query=std::process::Command::new("debugfs").args(["-R",&format!("imap {name}")]).arg(&source).output().unwrap();
    assert!(query.status.success());let mapping=String::from_utf8(query.stdout).unwrap();
    let location=mapping.split("located at block ").nth(1).unwrap();
    let block=location.split(',').next().unwrap().parse::<u64>().unwrap();
    let offset=usize::from_str_radix(location.split("offset 0x").nth(1).unwrap().trim(),16).unwrap();
    let mut image=File::open(source).unwrap();let mut page=vec![0;4096];
    image.seek(SeekFrom::Start(block*4096)).unwrap();image.read_exact(&mut page).unwrap();
    if let Some(stable)=state.borrow().stable.get(&(block*8)){page.copy_from_slice(stable);}
    let mut uuid=[0;16];image.seek(SeekFrom::Start(1024+104)).unwrap();image.read_exact(&mut uuid).unwrap();
    let raw=&mut page[offset..offset+256];mutate(raw);
    raw[124..126].fill(0);raw[130..132].fill(0);
    let seed=crc(crc(crc(!0,&uuid),&number.to_le_bytes()),&raw[100..104]);
    let checksum=crc(seed,raw);raw[124..126].copy_from_slice(&(checksum as u16).to_le_bytes());raw[130..132].copy_from_slice(&((checksum>>16) as u16).to_le_bytes());
    state.borrow_mut().stable.insert(block*8,page.clone());(block*8,page)
}
#[test]
fn overwrite_preserves_allocated_tail_beyond_partial_eof() {
    let (disk,state)=setup();let disk=clean_disk(disk);
    let size=69632u32-123;
    patch_inode(&state,|raw|raw[4..8].copy_from_slice(&size.to_le_bytes()));
    let original=read_contents(fresh_stable(state.borrow().stable.clone()));assert_eq!(original.len(),size as usize);
    let mut op=open_file(disk).overwrite_at(u64::from(size)-19,&[b'Z';19],200,0).unwrap();let mut done=None;
    for _ in 0..10000 {if let Some(c)=op.poll().unwrap(){done=Some(c);break;}}
    let disk=checkpoint(done.unwrap());let mut expected=original;expected[size as usize-19..].fill(b'Z');
    assert_eq!(read_contents(disk),expected);
    let query=std::process::Command::new("debugfs").args(["-R","bmap /extent-probe 16"])
        .arg(std::env::var_os("ALUMINOS_EXT4_RECOVERY_IMAGE").unwrap()).output().unwrap();
    let sector=String::from_utf8(query.stdout).unwrap().trim().parse::<u64>().unwrap()*8;
    assert!(state.borrow().stable[&sector][4096-123..].iter().all(|&b|b==b'Q'));
}
#[test]
fn overwrite_rejects_policy_flags_stale_inode_and_read_errors_before_any_write() {
    for mode in 0..5 {
        let (disk,state)=setup();let disk=clean_disk(disk);
        if mode<3 {patch_inode(&state,|raw|match mode {
            0=>raw[32..36].copy_from_slice(&0x80010u32.to_le_bytes()), // immutable
            1=>raw[32..36].copy_from_slice(&0x80020u32.to_le_bytes()), // append-only
            _=>{let bits=u16::from_le_bytes(raw[..2].try_into().unwrap())|0o4000;raw[..2].copy_from_slice(&bits.to_le_bytes());},
        });}
        let file=open_file(disk);let before=state.borrow().writes;
        if mode==3 {patch_inode(&state,|raw|raw[12..16].copy_from_slice(&123u32.to_le_bytes()));}
        if mode==4 {state.borrow_mut().fail_read=true;}
        let mut op=file.overwrite_at(17,b"replacement",200,0).unwrap();let mut failed=false;
        for _ in 0..10000 {match op.poll(){Ok(None)=>{},Err(_)=>{failed=true;break;},Ok(Some(_))=>panic!("invalid write committed")}}
        assert!(failed);assert_eq!(state.borrow().writes,before);assert!(matches!(op.poll(),Err(Error::State)));
    }
}

fn primary_replacement(disk:&mut Disk,time:u32)->aluminos_ext4::journal::JournalBlock {
    let mut bytes=[0;4096];disk.file.seek(SeekFrom::Start(0)).unwrap();disk.file.read_exact(&mut bytes).unwrap();
    bytes[1024..2048].copy_from_slice(&disk.state.borrow().stable[&2]);
    let sb=&mut bytes[1024..2048];sb[48..52].copy_from_slice(&time.to_le_bytes());
    let sum=crc(!0,&sb[..1020]);sb[1020..1024].copy_from_slice(&sum.to_le_bytes());
    aluminos_ext4::journal::JournalBlock{block:0,bytes}
}
#[test]
fn primary_commit_and_checkpoint_keep_new_superblock_atomic_with_data() {
    let (disk,state)=setup();let mut disk=clean_disk(disk);
    let old_time=u32::from_le_bytes(state.borrow().stable[&2][48..52].try_into().unwrap());
    let target=*state.borrow().stable.iter().find(|(_,b)|b==&&vec![b'R';4096]).unwrap().0;
    let primary=primary_replacement(&mut disk,345678901);
    let data=aluminos_ext4::journal::JournalBlock{block:target/8,bytes:[b'S';4096]};
    let mut commit=open_writer(disk).commit(&[primary,data],200,0).unwrap();
    let mut cuts=Vec::new();let mut committed=None;
    for _ in 0..1000 {
        let done=commit.poll().unwrap();let ack=done.is_some();
        cuts.push((state.borrow().stable.clone(),ack));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,ack));
        // No new superblock contents can reach their home location yet.
        assert_eq!(u32::from_le_bytes(state.borrow().stable[&2][48..52].try_into().unwrap()),old_time);
        if ack {committed=done;break;}
    }
    let mut checkpoint=committed.unwrap().checkpoint().unwrap();let mut durable=None;
    for _ in 0..1000 {
        let done=checkpoint.poll().unwrap();cuts.push((state.borrow().stable.clone(),true));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,true));
        if done.is_some(){durable=done;break;}
    }
    let done=durable.unwrap();assert_eq!(u32::from_le_bytes(done.recovery_superblock()[48..52].try_into().unwrap()),345678901);
    let mut finish=done.finish().unwrap();let mut final_disk=None;
    for _ in 0..1000 {
        let done=finish.poll().unwrap();cuts.push((state.borrow().stable.clone(),true));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,true));
        if let Some(done)=done {final_disk=Some(done.into_device());break;}
    }
    read_recovered_first(final_disk.unwrap(),b'S');
    assert_eq!(u32::from_le_bytes(state.borrow().stable[&2][48..52].try_into().unwrap()),345678901);
    let source=std::path::PathBuf::from(std::env::var_os("ALUMINOS_EXT4_RECOVERY_IMAGE").unwrap());
    let output=source.parent().unwrap().join(format!("native-primary-{}.raw",std::process::id()));
    copy_image(&source,&output);
    use std::io::Write;
    let mut image=std::fs::OpenOptions::new().write(true).open(&output).unwrap();
    for (&sector,bytes) in &state.borrow().stable {image.seek(SeekFrom::Start(sector*512)).unwrap();image.write_all(bytes).unwrap();}
    image.sync_all().unwrap();drop(image);
    let check=std::process::Command::new("e2fsck").arg("-fn").arg(&output).output().unwrap();
    assert!(check.status.success(),"{} {}",String::from_utf8_lossy(&check.stdout),String::from_utf8_lossy(&check.stderr));
    let cat=std::process::Command::new("debugfs").args(["-R","cat /extent-probe"]).arg(&output).output().unwrap();
    assert!(cat.status.success());
    assert_eq!(cat.stdout,read_contents(fresh_stable(state.borrow().stable.clone())));
    let mut ack_count=0;
    for (stable,ack) in cuts {
        let clean=stable[&2][96]&4==0;let (disk,s)=setup();s.borrow_mut().stable=stable;
        let disk=if clean {disk}else{clean_disk(disk)};
        let time=u32::from_le_bytes(s.borrow().stable[&2][48..52].try_into().unwrap());
        let first=s.borrow().stable[&target][0];
        assert!((time==old_time&&first==b'R')||(time==345678901&&first==b'S'),"superblock/data transaction split");
        if ack {assert_eq!(time,345678901);ack_count+=1;}
        read_recovered_first(disk,first);
    }
    assert!(ack_count>0);
}
#[test]
fn primary_commit_rejects_corrupt_identity_and_neighbor_changes_before_writes() {
    for mode in 0..10 {
        let (disk,state)=setup();let mut disk=clean_disk(disk);
        let mut block=primary_replacement(&mut disk,345678901);
        match mode {
            0=>block.bytes[1024+1020]^=1,
            1=>block.bytes[1024+104]^=1, // UUID with valid checksum
            2=>block.bytes[1024+224..1024+228].copy_from_slice(&12u32.to_le_bytes()),
            3=>block.bytes[1024+96]|=4, // callers cannot submit dirty primary
            4=>block.bytes[0]^=1,
            5=>block.bytes[2048]^=1,
            7=>block.bytes[1024+12..1024+16].fill(0xff), // impossible free blocks
            8=>block.bytes[1024+16..1024+20].fill(0xff), // impossible free inodes
            9=>block.bytes[1024+72..1024+76].copy_from_slice(&1u32.to_le_bytes()), // creator OS
            _=>{},
        }
        if (1..=3).contains(&mode)||mode>=7 {
            let sum=crc(!0,&block.bytes[1024..2044]);block.bytes[2044..2048].copy_from_slice(&sum.to_le_bytes());
        }
        let writer=open_writer(disk);let before=state.borrow().writes;
        if mode==6 {state.borrow_mut().fail_read=true;}
        if let Ok(mut commit)=writer.commit(&[block],200,0) {
            let mut failed=false;
            for _ in 0..100 {match commit.poll(){Ok(None)=>{},Err(_)=>{failed=true;break;},Ok(Some(_))=>panic!("bad primary committed")}}
            assert!(failed);assert!(matches!(commit.poll(),Err(Error::State)));
        }
        assert_eq!(state.borrow().writes,before);
    }
}

fn append_file(disk:Disk,input:&[u8])->Disk {append_named(disk,"/extent-probe",input)}
fn append_named(disk:Disk,name:&str,input:&[u8])->Disk {
    let mut append=open_named(disk,name).append(input,123456789,123456789).unwrap();
    for _ in 0..10000 {if let Some(done)=append.poll().unwrap(){return checkpoint(done);}}
    panic!("append timeout")
}
// Preserve every crash artifact without materializing its zero-filled holes.
fn copy_image(source:&std::path::Path,output:&std::path::Path){
    assert!(std::process::Command::new("cp").args(["--reflink=auto","--sparse=always"]).arg(source).arg(output).status().unwrap().success());
}
fn save_image(state:&State,label:&str)->std::path::PathBuf {
    let source=std::path::PathBuf::from(std::env::var_os("ALUMINOS_EXT4_RECOVERY_IMAGE").unwrap());
    let output=source.parent().unwrap().join(format!("native-{label}-{}.raw",std::process::id()));
    copy_image(&source,&output);
    use std::io::Write;
    let mut image=std::fs::OpenOptions::new().write(true).open(&output).unwrap();
    for (&sector,bytes) in &state.stable {image.seek(SeekFrom::Start(sector*512)).unwrap();image.write_all(bytes).unwrap();}
    image.sync_all().unwrap();output
}
#[test]
fn native_append_extends_file_and_preserves_allocations_across_reopen() {
    let (disk,state)=setup();let mut disk=clean_disk(disk);
    let mut expected=read_contents(fresh_stable(state.borrow().stable.clone()));
    let free=u32::from_le_bytes(state.borrow().stable[&2][12..16].try_into().unwrap());
    for length in [4096,65536,513] {
        let input:Vec<u8>=(0..length).map(|i|((i*19+3)%251) as u8).collect();
        disk=append_file(disk,&input);expected.extend(input);
        assert_eq!(read_contents(fresh_stable(state.borrow().stable.clone())),expected);
    }
    assert_eq!(u32::from_le_bytes(state.borrow().stable[&2][12..16].try_into().unwrap()),free-18);
    drop(disk);
    let path=save_image(&state.borrow(),"append");
    let check=std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
    assert!(check.status.success(),"{} {}",String::from_utf8_lossy(&check.stdout),String::from_utf8_lossy(&check.stderr));
    let cat=std::process::Command::new("debugfs").args(["-R","cat /extent-probe"]).arg(&path).output().unwrap();
    assert!(cat.status.success());assert_eq!(cat.stdout,expected);
    let map=std::process::Command::new("debugfs").args(["-R","bmap /extent-probe 34"]).arg(&path).output().unwrap();
    let last=String::from_utf8(map.stdout).unwrap().trim().parse::<u64>().unwrap()*8;
    assert!(state.borrow().stable[&last][513..].iter().all(|&b|b==0),"new tail leaked old device contents");
}
fn block_contents(stable:&BTreeMap<u64,Vec<u8>>,sector:u64)->Vec<u8> {
    let mut file=File::open(std::env::var_os("ALUMINOS_EXT4_RECOVERY_IMAGE").unwrap()).unwrap();
    let mut bytes=vec![0;4096];file.seek(SeekFrom::Start(sector*512)).unwrap();file.read_exact(&mut bytes).unwrap();
    for (&start,data) in stable {
        let a=(start*512).max(sector*512);let b=(start*512+data.len() as u64).min(sector*512+4096);
        if a<b{bytes[(a-sector*512) as usize..(b-sector*512) as usize].copy_from_slice(&data[(a-start*512) as usize..(b-start*512) as usize]);}
    }
    bytes
}
#[test]
fn append_crash_recovery_keeps_size_bitmap_counters_and_data_in_one_transaction() {
    let (disk,state)=setup();let disk=clean_disk(disk);let old=state.borrow().stable.clone();
    let original=read_contents(fresh_stable(old.clone()));let mut expected=original.clone();expected.extend([b'V';4096]);
    let mut append=open_file(disk).append(&[b'V';4096],123456789,0).unwrap();let base=state.borrow().writes;
    let mut cuts=Vec::new();let mut committed=None;
    for _ in 0..10000 {
        let polls=state.borrow().polls;let done=append.poll().unwrap();assert!(state.borrow().polls<=polls+2);
        let ack=done.is_some();
        if state.borrow().writes>base {
            cuts.push((state.borrow().stable.clone(),ack));
            let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,ack));
        }
        if ack{committed=done;break;}
    }
    let mut write=committed.unwrap().checkpoint().unwrap();let mut durable=None;
    for _ in 0..1000 {
        let done=write.poll().unwrap();cuts.push((state.borrow().stable.clone(),true));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,true));
        if done.is_some(){durable=done;break;}
    }
    let mut finish=durable.unwrap().finish().unwrap();let mut final_disk=None;
    for _ in 0..1000 {
        let done=finish.poll().unwrap();cuts.push((state.borrow().stable.clone(),true));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,true));
        if let Some(done)=done{final_disk=Some(done.into_device());break;}
    }
    assert_eq!(read_contents(final_disk.unwrap()),expected);
    let new=state.borrow().stable.clone();let header=state.borrow().header.unwrap().0*8;
    let homes:Vec<u64>=new.keys().copied().filter(|s|!(*s>=header&&*s<header+72)&&*s!=2).collect();
    assert!(homes.len()>=6);let mut acknowledged=0;
    for (stable,ack) in cuts {
        let clean=stable[&2][96]&4==0;let (disk,reboot)=setup();reboot.borrow_mut().stable=stable;
        let disk=if clean{disk}else{clean_disk(disk)};
        let actual=read_contents(disk);assert!(actual==original||actual==expected);
        let accepted=actual==expected;
        for &home in &homes {
            assert_eq!(block_contents(&reboot.borrow().stable,home),block_contents(if accepted{&new}else{&old},home),"allocation metadata split at sector {home}");
        }
        if ack{assert!(accepted);acknowledged+=1;}
    }
    assert!(acknowledged>0);
}
#[test]
fn append_refuses_busy_oversized_empty_and_read_failures_without_writes() {
    for mode in [0,2,3,4] {
        let (disk,state)=setup();let disk=clean_disk(disk);
        let mut file=open_file(disk);let before=state.borrow().writes;
        if mode==0{file.read_at(0,1).unwrap();}
        if mode==4{state.borrow_mut().fail_read=true;}
        let bytes=vec![0;if mode==2{aluminos_ext4::MAX_WRITE_BYTES+1}else if mode==3{0}else{4096}];
        match file.append(&bytes,200,0) {
            Err(_)=>{},Ok(mut op)=>{
                let mut failed=false;
                for _ in 0..10000{match op.poll(){Ok(None)=>{},Err(_)=>{failed=true;break;},Ok(Some(_))=>panic!("invalid append committed")}}
                assert!(failed);assert!(matches!(op.poll(),Err(Error::State)));
            },
        }
        assert_eq!(state.borrow().writes,before);
    }
}

#[test]
fn append_distinguishes_full_disk_fragmentation_and_bad_bitmap_without_writes() {
    for mode in 0..3 {
        let (disk,state)=setup();let disk=clean_disk(disk);
        alter_allocation_bitmap(&state,mode);
        let original=read_contents(fresh_stable(state.borrow().stable.clone()));
        let mut append=open_file(disk).append(&[0x5Au8;8192],200,0).unwrap();let before=state.borrow().writes;let mut error=None;let mut committed=None;
        for _ in 0..10000 {match append.poll(){Ok(None)=>{},Err(e)=>{error=Some(e);break;},Ok(Some(done))=>{committed=Some(done);break;}}}
        if mode==1 {
            // Checkerboard 1-block fragmentation now succeeds via single-block extent fallback.
            // Note: alter_allocation_bitmap(_, 1) sets odd bits without attaching them to an inode,
            // so e2fsck on a genuinely fragmented disk is verified in
            // `fragmented_one_block_and_cross_group_metadata_allocation_pass_e2fsck`.
            assert_eq!(error,None);
            let disk=checkpoint(committed.expect("1-block fragmented append should commit"));
            let mut expected=original;expected.extend([0x5Au8;8192]);
            assert_eq!(read_contents(disk),expected);
        } else {
            assert!(committed.is_none(),"invalid allocation committed");
            assert_eq!(error,Some(match mode{0=>Error::NoSpace,_=>Error::Corrupt}));
            assert_eq!(state.borrow().writes,before);
        }
    }
}

#[test]
fn root_growth_allocates_metadata_and_data_together_and_survives_crashes() {tree_growth_case("/root-full",32768,2);}
#[test]
fn full_external_leaf_adds_a_branch_atomically_and_survives_crashes() {tree_growth_case("/leaf-full",680*4096,2);}
#[test]
fn full_root_index_grows_a_level_atomically_and_survives_crashes() {tree_growth_case("/index-full",2713*4096,3);}
fn tree_growth_case(name:&str,size:usize,allocated:u32) {
    let (disk,state)=setup();let mut disk=clean_disk(disk);
    if allocated==3 {
        // e2fsprogs leaves one spare slot per leaf when splitting. Fill the
        // final slot natively, then prevent the next append merging with it.
        let mut op=open_named(disk,name).append(&[b'F';4096],123456788,0).unwrap();
        let mut done=None;
        for _ in 0..10000 {if let Some(value)=op.poll().unwrap(){done=Some(value);break;}}
        disk=checkpoint(done.unwrap());disk=append_file(disk,&[b'B';4096]);
    }
    let old=state.borrow().stable.clone();
    let original=read_named(fresh_stable(old.clone()),name);assert_eq!(original.len(),size);
    let free=u32::from_le_bytes(old[&2][12..16].try_into().unwrap());
    let mut expected=original.clone();expected.extend([b'G';4096]);
    let mut op=open_named(disk,name).append(&[b'G';4096],123456789,0).unwrap();
    let mut cuts=Vec::new();let mut committed=None;
    for _ in 0..10000 {
        let done=op.poll().unwrap();let ack=done.is_some();
        cuts.push((state.borrow().stable.clone(),ack));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,ack));
        if ack{committed=done;break;}
    }
    let mut write=committed.unwrap().checkpoint().unwrap();let mut durable=None;
    for _ in 0..1000 {
        let done=write.poll().unwrap();cuts.push((state.borrow().stable.clone(),true));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,true));
        if done.is_some(){durable=done;break;}
    }
    let mut finish=durable.unwrap().finish().unwrap();let mut final_disk=None;
    for _ in 0..1000 {if let Some(done)=finish.poll().unwrap(){final_disk=Some(done.into_device());break;}}
    assert_eq!(read_named(final_disk.unwrap(),name),expected);
    let new=state.borrow().stable.clone();assert_eq!(u32::from_le_bytes(new[&2][12..16].try_into().unwrap()),free-allocated);
    let path=save_image(&state.borrow(),name.strip_prefix('/').unwrap());
    let check=std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
    assert!(check.status.success(),"{} {}",String::from_utf8_lossy(&check.stdout),String::from_utf8_lossy(&check.stderr));
    let stat=std::process::Command::new("debugfs").args(["-R",&format!("stat {name}")]).arg(&path).output().unwrap();
    assert!(String::from_utf8_lossy(&stat.stdout).contains("(ETB0)"));
    let cat=std::process::Command::new("debugfs").args(["-R",&format!("cat {name}")]).arg(&path).output().unwrap();assert_eq!(cat.stdout,expected);
    let header=state.borrow().header.unwrap().0*8;
    let homes:Vec<u64>=new.keys().copied().filter(|s|!(*s>=header&&*s<header+8*(7+u64::from(allocated)))&&*s!=2).collect();
    assert!(homes.len()>=6);let mut acknowledged=0;
    for (stable,ack) in cuts {
        let clean=stable[&2][96]&4==0;let (disk,reboot)=setup();reboot.borrow_mut().stable=stable;
        let disk=if clean{disk}else{clean_disk(disk)};
        let actual=read_named(disk,name);assert!(actual==original||actual==expected);
        let accepted=actual==expected;
        for &home in &homes {assert_eq!(block_contents(&reboot.borrow().stable,home),block_contents(if accepted{&new}else{&old},home),"root allocation split at sector {home}");}
        if ack{assert!(accepted);acknowledged+=1;}
    }
    assert!(acknowledged>0);
}

#[test]
fn partial_eof_append_preserves_prefix_and_zeroes_unwritten_tail() {
    for (old_size,length) in [(69600usize,17usize),(69600,32),(69600,33),(69600,65536),(32737,17),(32737,65536)] {
        let (disk,state)=setup();let disk=clean_disk(disk);
        let (name,number)=if old_size==32737{("/root-full",14)}else{("/extent-probe",12)};
        patch_named_inode(&state,name,number,|raw|raw[4..8].copy_from_slice(&(old_size as u32).to_le_bytes()));
        let original=read_named(fresh_stable(state.borrow().stable.clone()),name);
        let free=u32::from_le_bytes(state.borrow().stable[&2][12..16].try_into().unwrap());
        let input:Vec<u8>=(0..length).map(|i|(i%251) as u8).collect();
        let disk=append_named(disk,name,&input);let mut expected=original;expected.extend(input);
        assert_eq!(read_named(disk,name),expected);
        // The sparse case fills the trailing hole of a full inline root,
        // which also requires allocating its external extent leaf.
        let allocated=if old_size==32737{(old_size%4096+length).div_ceil(4096)+1}else{(old_size%4096+length).div_ceil(4096)-1};
        assert_eq!(u32::from_le_bytes(state.borrow().stable[&2][12..16].try_into().unwrap()),free-allocated as u32);
        let path=save_image(&state.borrow(),&format!("partial-append-{old_size}-{length}"));
        let cat=std::process::Command::new("debugfs").args(["-R",&format!("cat {name}")]).arg(&path).output().unwrap();assert_eq!(cat.stdout,expected);
        let check=std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
        assert!(check.status.success(),"{} {}",String::from_utf8_lossy(&check.stdout),String::from_utf8_lossy(&check.stderr));
        let last=(expected.len()-1)/4096;
        let map=std::process::Command::new("debugfs").args(["-R",&format!("bmap {name} {last}")]).arg(&path).output().unwrap();
        let block=String::from_utf8(map.stdout).unwrap().trim().parse::<u64>().unwrap();
        let page=block_contents(&state.borrow().stable,block*8);let end=expected.len()%4096;
        if end!=0{assert!(page[end..].iter().all(|&b|b==0));}
    }
}

#[test]
fn partial_append_is_atomic_through_commit_checkpoint_and_finish() {
    for length in [17,4096] {
        let (disk,state)=setup();let disk=clean_disk(disk);
        patch_inode(&state,|raw|raw[4..8].copy_from_slice(&69600u32.to_le_bytes()));
        let old=state.borrow().stable.clone();let original=read_contents(fresh_stable(old.clone()));
        let mut expected=original.clone();expected.extend(vec![b'P';length]);
        let mut append=open_file(disk).append(&vec![b'P';length],200,0).unwrap();
        let mut cuts=Vec::new();let mut committed=None;
        for _ in 0..10000 {
            let done=append.poll().unwrap();let ack=done.is_some();
            cuts.push((state.borrow().stable.clone(),ack));
            let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,ack));
            if ack{committed=done;break;}
        }
        let mut write=committed.unwrap().checkpoint().unwrap();let mut durable=None;
        for _ in 0..1000 {
            let done=write.poll().unwrap();cuts.push((state.borrow().stable.clone(),true));
            let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,true));
            if done.is_some(){durable=done;break;}
        }
        let mut finish=durable.unwrap().finish().unwrap();let mut finished=false;
        for _ in 0..1000 {
            let done=finish.poll().unwrap();cuts.push((state.borrow().stable.clone(),true));
            let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,true));
            if done.is_some(){finished=true;break;}
        }
        assert!(finished);let new=state.borrow().stable.clone();let header=state.borrow().header.unwrap().0*8;
        let homes:Vec<u64>=new.keys().copied().filter(|s|!(*s>=header&&*s<header+80)&&*s!=2).collect();
        for (stable,ack) in cuts {
            let clean=stable[&2][96]&4==0;let (disk,reboot)=setup();reboot.borrow_mut().stable=stable;
            let disk=if clean{disk}else{clean_disk(disk)};let actual=read_contents(disk);
            assert!(actual==original||actual==expected);if ack{assert_eq!(actual,expected);}
            let chosen=if actual==expected{&new}else{&old};
            for &home in &homes {assert_eq!(block_contents(&reboot.borrow().stable,home),block_contents(chosen,home),"partial append split at {home}");}
        }
    }
}

#[track_caller]
fn session_event(session:&mut aluminos_ext4::WriteSession<Disk>)->aluminos_ext4::SessionEvent {
    for _ in 0..10000 {if let Some(event)=session.poll().unwrap(){return event;}}
    panic!("writable session timeout")
}
#[test]
fn writable_session_preserves_handles_and_refreshes_duplicate_inode_caches() {
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);
    let (session,first)=ReadSession::from_handle(open_file(disk)).unwrap();
    let mut session=session.into_writable().ok().unwrap();
    session.open_inode(12).unwrap();let SessionEvent::Opened(second,_)=session_event(&mut session) else {panic!("open")};
    session.open_inode(13).unwrap();let SessionEvent::Opened(other,_)=session_event(&mut session) else {panic!("open")};
    // Fill the alias's external extent cache before extending its inode.
    session.read_at(second,65536,4096).unwrap();let SessionEvent::Read(old)=session_event(&mut session) else {panic!("read")};assert_eq!(old,vec![b'Q';4096]);
    let other_size=session.len(other).unwrap();let mut size=session.len(first).unwrap();let mut tail=Vec::new();
    for (id,length) in [(first,513),(second,17),(first,4096)] {
        let input=vec![(length%251) as u8;length];
        session.append(id,&input,300,0).unwrap();
        assert_eq!(session.read_at(other,0,1),Err(Error::State));
        assert_eq!(session.close(id),Err(Error::State));
        assert_eq!(session.append(id,&input,300,0),Err(Error::State));
        let SessionEvent::Written{file,bytes,..}=session_event(&mut session) else {panic!("write")};
        assert_eq!(file,id);assert_eq!(bytes,length);size+=length as u64;tail.extend(input);
        assert_eq!(session.len(first),Ok(size));assert_eq!(session.len(second),Ok(size));assert_eq!(session.len(other),Ok(other_size));
        assert!(state.borrow().volatile.is_empty());assert_eq!(state.borrow().stable[&2][96]&4,0);
        session.read_at(second,69632,tail.len()).unwrap();
        let SessionEvent::Read(actual)=session_event(&mut session) else {panic!("read alias")};assert_eq!(actual,tail);
    }
    session.overwrite_at(second,69633,b"updated",301,0).unwrap();
    assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes:7,..}));tail[1..8].copy_from_slice(b"updated");
    session.read_at(first,69632,tail.len()).unwrap();let SessionEvent::Read(actual)=session_event(&mut session) else {panic!("read refreshed")};assert_eq!(actual,tail);
    assert_eq!(session.overwrite_at(first,u64::MAX,b"x",301,0),Err(Error::Unsupported));
    assert_eq!(session.append(first,&[],301,0),Err(Error::Unsupported));
    // Invalid request validation retains the session and its device owner.
    session.read_at(other,0,1).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(_)));
    for id in [first,second,other]{session.close(id).unwrap();}
    assert_eq!(session.read_at(first,0,1),Err(Error::State));assert!(session.release().is_ok());
    let path=save_image(&state.borrow(),"writable-session");
    let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();
    assert!(check.status.success(),"{} {}",String::from_utf8_lossy(&check.stdout),String::from_utf8_lossy(&check.stderr));
}
#[test]
fn writable_session_never_acknowledges_failed_flush_or_reuses_uncertain_owner() {
    use aluminos_ext4::ReadSession;
    let (disk,state)=setup();let disk=clean_disk(disk);
    let (session,id)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.append(id,b"durable?",300,0).unwrap();state.borrow_mut().fail_flush=true;
    let mut failed=false;
    for _ in 0..10000 {match session.poll(){Ok(None)=>{},Ok(Some(_))=>panic!("false write acknowledgement"),Err(_)=>{failed=true;break;}}}
    assert!(failed);assert!(matches!(session.poll(),Err(Error::State)));assert_eq!(session.read_at(id,0,1),Err(Error::State));
    assert!(session.release().is_err());
}

fn alter_allocation_bitmap(state:&Rc<RefCell<State>>,mode:u32) {
        let mut descriptor=block_contents(&state.borrow().stable,8);
        let bitmap_sector=(u64::from(u32::from_le_bytes(descriptor[..4].try_into().unwrap()))|
            (u64::from(u32::from_le_bytes(descriptor[32..36].try_into().unwrap()))<<32))*8;
        let mut bitmap=block_contents(&state.borrow().stable,bitmap_sector);
        if mode==0{bitmap.fill(255);}
        else if mode==3 {
            let free=(0..32768).find(|&i|bitmap[i/8]&(1<<(i%8))==0).unwrap();
            bitmap.fill(255);bitmap[free/8]&=!(1<<(free%8));
        }
        else if mode==1 {for i in 0..32768 {if i%2==1 {bitmap[i/8]|=1<<(i%8);}}}
        else if mode==4 {for i in 0..32768 {if i%17==16 {bitmap[i/8]|=1<<(i%8);}}}
        let free=bitmap.iter().map(|b|b.count_zeros()).sum::<u32>();
        let mut sb=state.borrow().stable[&2].clone();let seed=crc(!0,&sb[104..120]);
        let sum=crc(seed,&bitmap);
        descriptor[24..26].copy_from_slice(&(sum as u16).to_le_bytes());descriptor[56..58].copy_from_slice(&((sum>>16) as u16).to_le_bytes());
        descriptor[12..14].copy_from_slice(&(free as u16).to_le_bytes());descriptor[44..46].copy_from_slice(&((free>>16) as u16).to_le_bytes());
        descriptor[30..32].fill(0);let sum=crc(crc(seed,&0u32.to_le_bytes()),&descriptor[..64]);descriptor[30..32].copy_from_slice(&(sum as u16).to_le_bytes());
        sb[12..16].copy_from_slice(&free.to_le_bytes());sb[344..348].fill(0);
        let sum=crc(!0,&sb[..1020]);sb[1020..1024].copy_from_slice(&sum.to_le_bytes());
        if mode==2 {bitmap[4095]^=1;}
        {
            let mut s=state.borrow_mut();persist(&mut s.stable,2,sb);persist(&mut s.stable,8,descriptor);persist(&mut s.stable,bitmap_sector,bitmap);
        }
}

#[test]
fn session_sync_waits_for_flush_and_rejects_busy_or_closed_handles() {
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);
    let (session,id)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.append(id,b"sync",300,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
    for data_only in [false,true] {
        let before=state.borrow().flushes;
        if data_only{session.fdatasync(id).unwrap();}else{session.fsync(id).unwrap();}
        assert_eq!(session.read_at(id,0,1),Err(Error::State));assert_eq!(session.close(id),Err(Error::State));
        assert!(session.poll().unwrap().is_none());assert_eq!(state.borrow().flushes,before+1);
        assert!(session.poll().unwrap().is_none()); // completion deliberately delayed
        let SessionEvent::Synced(done)=session_event(&mut session) else {panic!("sync event")};assert_eq!(done,id);
        assert_eq!(state.borrow().flushes,before+1);assert!(state.borrow().volatile.is_empty());
    }
    session.close(id).unwrap();let before=state.borrow().flushes;
    assert_eq!(session.fsync(id),Err(Error::State));assert_eq!(state.borrow().flushes,before);assert!(session.release().is_ok());
}
#[test]
fn session_sync_failure_never_returns_success_or_releases_device() {
    use aluminos_ext4::ReadSession;
    let (disk,state)=setup();let disk=clean_disk(disk);
    let (session,id)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    state.borrow_mut().fail_flush=true;session.fsync(id).unwrap();let mut failed=false;
    for _ in 0..100 {match session.poll(){Ok(None)=>{},Ok(Some(_))=>panic!("failed flush acknowledged"),Err(Error::Io(Io::Device))=>{failed=true;break;},Err(e)=>panic!("{e:?}")}}
    assert!(failed);assert_eq!(session.fdatasync(id),Err(Error::State));assert!(session.release().is_err());
}
#[test]
fn session_keeps_handles_after_unpublished_allocation_failure() {
    use aluminos_ext4::{ReadSession,SessionEvent};
    for mode in [0,3] {
        let (disk,state)=setup();let disk=clean_disk(disk);alter_allocation_bitmap(&state,mode);
        let (session,id)=ReadSession::from_handle(open_named(disk,if mode==3{"/root-full"}else{"/extent-probe"})).unwrap();let mut session=session.into_writable().ok().unwrap();
        let original_size=session.len(id).unwrap();let original=state.borrow().stable.clone();let writes=state.borrow().writes;
        session.append(id,&vec![b'A';if mode==3{4096}else{8192}],300,0).unwrap();let mut failed=false;
        for _ in 0..10000 {match session.poll(){Ok(None)=>{},Ok(Some(_))=>panic!("allocation unexpectedly committed"),Err(e)=>{assert_eq!(e,Error::NoSpace);failed=true;break;}}}
        assert!(failed);assert_eq!(session.len(id),Ok(original_size));assert_eq!(state.borrow().writes,writes);assert_eq!(state.borrow().stable,original);
        session.read_at(id,0,4).unwrap();let SessionEvent::Read(bytes)=session_event(&mut session) else{panic!("read after full disk")};assert_eq!(bytes,if mode==3{b"AAAA"}else{b"RRRR"});
        // Existing allocated bytes remain writable even when new allocation fails.
        session.overwrite_at(id,0,b"safe",301,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes:4,..}));
        session.fsync(id).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Synced(_)));
        session.read_at(id,0,4).unwrap();let SessionEvent::Read(bytes)=session_event(&mut session) else{panic!("read overwrite")};assert_eq!(bytes,b"safe");
        session.close(id).unwrap();assert!(session.release().is_ok());
    }
}

#[test]
fn directory_handles_sync_without_exposing_metadata_as_regular_file_bytes() {
    use aluminos_ext4::{ReadSession,SessionEvent,FileKind};
    let (disk,state)=setup();let disk=clean_disk(disk);
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    assert_eq!(session.kind(file),Ok(FileKind::Regular));
    for path in ["/","/lost+found"] {
        session.open_directory(path).unwrap();let SessionEvent::Opened(dir,_)=session_event(&mut session) else {panic!("directory open")};
        assert_eq!(session.kind(dir),Ok(FileKind::Directory));
        let writes=state.borrow().writes;let stable=state.borrow().stable.clone();
        assert_eq!(session.read_at(dir,0,4096),Err(Error::Unsupported));
        assert_eq!(session.overwrite_at(dir,0,b"corrupt directory",300,0),Err(Error::Unsupported));
        assert_eq!(session.append(dir,b"bad",300,0),Err(Error::Unsupported));
        assert_eq!(state.borrow().writes,writes);assert_eq!(state.borrow().stable,stable);
        session.fsync(dir).unwrap();let SessionEvent::Synced(id)=session_event(&mut session) else {panic!("directory sync")};assert_eq!(id,dir);
        session.close(dir).unwrap();assert_eq!(session.kind(dir),Err(Error::State));
    }
    for (path,directory) in [("/extent-probe",true),("/lost+found",false)] {
        if directory{session.open_directory(path).unwrap();}else{session.open_path(path).unwrap();}
        let mut rejected=false;
        for _ in 0..10000 {match session.poll(){Ok(None)=>{},Err(e) if e==if directory{Error::NotDirectory}else{Error::Unsupported}=>{rejected=true;break;},other=>{assert!(other.is_err());panic!("wrong kind result");}}}
        assert!(rejected);
        session.read_at(file,0,1).unwrap();let SessionEvent::Read(bytes)=session_event(&mut session) else {panic!("existing file survived")};assert_eq!(bytes,b"R");
    }
    session.open_directory("/lost+found/nested/child").unwrap();
    let mut rejected=false;
    for _ in 0..10000 {match session.poll(){Ok(None)=>{},Err(Error::NotDirectory)=>{rejected=true;break;},_=>panic!("non-directory ancestor accepted")}}
    assert!(rejected);session.close(file).unwrap();assert!(session.release().is_ok());
}

fn directory_name(stable:BTreeMap<u64,Vec<u8>>,name:&[u8])->Result<u32,Error> {
    directory_name_at(stable,2,name)
}
fn directory_name_at(stable:BTreeMap<u64,Vec<u8>>,directory:u32,name:&[u8])->Result<u32,Error> {
    let mut lookup=aluminos_ext4::InspectDirectory::start(fresh_stable(stable),directory,name)?;
    for _ in 0..10000 {if let Some(number)=lookup.poll()?{return Ok(number);}}
    panic!("lookup timeout")
}
#[test]
fn rename_journals_namespace_and_inodes_atomically_across_power_cuts() {rename_crash_case(2,"/renamed-file",false);}
#[test]
fn cross_directory_rename_journals_both_parents_atomically_across_power_cuts() {rename_crash_case(11,"/lost+found/renamed-file",false);}
#[test]
fn hardlink_journals_new_name_and_link_count_together_across_power_cuts() {rename_crash_case(11,"/lost+found/renamed-file",true);}
fn rename_crash_case(destination:u32,new_path:&str,link:bool) {
    let (disk,state)=setup();let disk=clean_disk(disk);let old=state.borrow().stable.clone();
    let expected=read_contents(fresh_stable(old.clone()));
    let source=std::env::var_os("ALUMINOS_EXT4_RECOVERY_IMAGE").unwrap();
    let before=std::process::Command::new("debugfs").args(["-R","stat /extent-probe"]).arg(&source).output().unwrap();
    let mut poll:Box<dyn FnMut()->Result<Option<aluminos_ext4::Committed<Disk>>,Error>>=if link {
        let mut op=aluminos_ext4::Link::between(disk,2,b"extent-probe",destination,b"renamed-file",123456789,1234).unwrap();Box::new(move||op.poll())
    }else{
        let mut op=aluminos_ext4::Rename::between(disk,2,b"extent-probe",destination,b"renamed-file",123456789,1234).unwrap();Box::new(move||op.poll())
    };
    let mut cuts=Vec::new();let mut committed=None;
    for _ in 0..10000 {
        let done=poll().unwrap();let ack=done.is_some();
        cuts.push((state.borrow().stable.clone(),ack));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,ack));
        if ack{committed=done;break;}
    }
    let mut write=committed.unwrap().checkpoint().unwrap();let mut durable=None;
    for _ in 0..1000 {
        let done=write.poll().unwrap();cuts.push((state.borrow().stable.clone(),true));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,true));
        if done.is_some(){durable=done;break;}
    }
    let mut finish=durable.unwrap().finish().unwrap();let mut device=None;
    for _ in 0..1000 {
        let done=finish.poll().unwrap();cuts.push((state.borrow().stable.clone(),true));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,true));
        if let Some(done)=done{device=Some(done.into_device());break;}
    }
    assert_eq!(read_named(device.unwrap(),new_path),expected);
    let new=state.borrow().stable.clone();let header=state.borrow().header.unwrap().0*8;
    let homes:Vec<u64>=new.keys().copied().filter(|s|!(*s>=header&&*s<header+8*67)&&*s!=2).collect();
    for (stable,ack) in cuts {
        let clean=stable[&2][96]&4==0;let (disk,reboot)=setup();reboot.borrow_mut().stable=stable;
        if !clean{drop(clean_disk(disk));}
        let recovered=reboot.borrow().stable.clone();
        let old_name=directory_name(recovered.clone(),b"extent-probe");let new_name=directory_name_at(recovered.clone(),destination,b"renamed-file");
        let renamed=match (old_name,new_name){(Ok(12),Err(Error::NotFound))=>false,(Err(Error::NotFound),Ok(12)) if !link=>true,(Ok(12),Ok(12)) if link=>true,pair=>panic!("split namespace: {pair:?}")};
        if ack{assert!(renamed);}
        for &home in &homes{assert_eq!(block_contents(&recovered,home),block_contents(if renamed{&new}else{&old},home),"rename inode/dir split at {home}");}
    }
    let path=save_image(&state.borrow(),&format!("namespace-{destination}-{link}"));
    let check=std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
    assert!(check.status.success(),"{} {}",String::from_utf8_lossy(&check.stdout),String::from_utf8_lossy(&check.stderr));
    let cat=std::process::Command::new("debugfs").args(["-R",&format!("cat {new_path}")]).arg(&path).output().unwrap();assert_eq!(cat.stdout,expected);
    let after=std::process::Command::new("debugfs").args(["-R",&format!("stat {new_path}")]).arg(&path).output().unwrap();
    let before=String::from_utf8(before.stdout).unwrap();let after=String::from_utf8(after.stdout).unwrap();
    for field in [" mtime:"," atime:"]{assert_eq!(before.lines().find(|l|l.starts_with(field)),after.lines().find(|l|l.starts_with(field)));}
    assert!(after.contains("ctime: 0x075bcd15:00001348"));
}
#[test]
fn rename_rejects_missing_and_existing_names_without_writes() {
    for (old,new,error) in [("absent","new",Error::NotFound),("extent-probe","lost+found",Error::Exists)] {
        let (disk,state)=setup();let disk=clean_disk(disk);let before=state.borrow().stable.clone();let writes=state.borrow().writes;
        let mut op=aluminos_ext4::Rename::start(disk,2,old.as_bytes(),new.as_bytes(),300,0).unwrap();let mut failed=false;
        for _ in 0..10000 {match op.poll(){Ok(None)=>{},Err(actual)=>{assert_eq!(actual,error);failed=true;break;},Ok(Some(_))=>panic!("rename unexpectedly committed")}}
        assert!(failed);assert_eq!(state.borrow().writes,writes);assert_eq!(state.borrow().stable,before);
    }
}

#[test]
fn session_rename_preserves_open_aliases_and_allows_followup_writes() {
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);
    let (session,first)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_inode(12).unwrap();let SessionEvent::Opened(second,_)=session_event(&mut session) else{panic!("alias")};
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session) else{panic!("root")};
    session.read_at(second,65536,4096).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(_)));
    assert_eq!(session.rename_noreplace(first,"extent-probe","new",300,0),Err(Error::Unsupported));
    assert_eq!(session.rename_noreplace(root,"extent-probe","../bad",300,0),Err(Error::Unsupported));
    for (old,new,error) in [("missing","new",Error::NotFound),("extent-probe","lost+found",Error::Exists)] {
        let writes=state.borrow().writes;session.rename_noreplace(root,old,new,300,0).unwrap();let mut failed=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(e)=>{assert_eq!(e,error);failed=true;break;},Ok(Some(_))=>panic!("rejected rename acknowledged")}}
        assert!(failed);assert_eq!(state.borrow().writes,writes);
        session.read_at(first,0,1).unwrap();let SessionEvent::Read(bytes)=session_event(&mut session) else{panic!("read after rejection")};assert_eq!(bytes,b"R");
    }
    for (old,new) in [("extent-probe","renamed"),("renamed","final-name")] {
        session.rename_noreplace(root,old,new,301,0).unwrap();assert_eq!(session.close(first),Err(Error::State));
        let SessionEvent::Renamed{directory}=session_event(&mut session) else{panic!("rename event")};assert_eq!(directory,root);
        assert!(state.borrow().volatile.is_empty());assert_eq!(state.borrow().stable[&2][96]&4,0);
        session.open_path(&format!("/{old}")).unwrap();let mut missing=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::NotFound)=>{missing=true;break;},_=>panic!("old name survived")}}assert!(missing);
        session.open_path(&format!("/{new}")).unwrap();let SessionEvent::Opened(reopened,_)=session_event(&mut session) else{panic!("new name")};
        // These writes compare cached raw inode checksums with disk, so stale
        // alias refresh would fail even though data extents did not change.
        session.overwrite_at(first,0,b"new",302,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes:3,..}));
        session.overwrite_at(second,3,b"!",303,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes:1,..}));
        session.read_at(reopened,0,4).unwrap();let SessionEvent::Read(bytes)=session_event(&mut session) else{panic!("new path contents")};assert_eq!(bytes,b"new!");
        session.fsync(root).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Synced(_)));session.close(reopened).unwrap();
    }
    for id in [first,second,root]{session.close(id).unwrap();}assert!(session.release().is_ok());
    let path=save_image(&state.borrow(),"session-rename");let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();
    assert!(check.status.success(),"{} {}",String::from_utf8_lossy(&check.stdout),String::from_utf8_lossy(&check.stderr));
}

#[test]
fn session_moves_file_between_directories_preserving_open_handles() {
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session) else{panic!("root")};
    session.open_directory("/lost+found").unwrap();let SessionEvent::Opened(folder,_)=session_event(&mut session) else{panic!("folder")};
    let writes=state.borrow().writes;
    session.rename_to_noreplace(root,"extent-probe",folder,"nested",300,0).unwrap();let mut rejected=false;
    for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::Exists)=>{rejected=true;break;},_=>panic!("destination collision")}}
    assert!(rejected);assert_eq!(state.borrow().writes,writes);
    for (source,old,destination,new,path) in [(root,"extent-probe",folder,"moved","/lost+found/moved"),(folder,"moved",root,"returned","/returned")] {
        session.rename_to_noreplace(source,old,destination,new,301,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Renamed{..}));
        session.overwrite_at(file,0,b"move",302,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes:4,..}));
        session.open_path(path).unwrap();let SessionEvent::Opened(reopened,_)=session_event(&mut session) else{panic!("moved path")};
        session.read_at(reopened,0,4).unwrap();let SessionEvent::Read(bytes)=session_event(&mut session) else{panic!("moved read")};assert_eq!(bytes,b"move");
        for dir in [source,destination]{session.fsync(dir).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Synced(_)));}
        session.close(reopened).unwrap();
    }
    for id in [file,root,folder]{session.close(id).unwrap();}assert!(session.release().is_ok());
    let path=save_image(&state.borrow(),"cross-directory-session");let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();
    assert!(check.status.success(),"{} {}",String::from_utf8_lossy(&check.stdout),String::from_utf8_lossy(&check.stderr));
}

#[test]
fn session_hardlink_shares_file_data_and_refreshes_inode_link_count() {
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session) else{panic!("root")};
    session.open_directory("/lost+found").unwrap();let SessionEvent::Opened(folder,_)=session_event(&mut session) else{panic!("folder")};
    for (destination,name,path) in [(root,"root-link","/root-link"),(folder,"nested-link","/lost+found/nested-link")] {
        session.link(root,"extent-probe",destination,name,300,0).unwrap();let SessionEvent::Linked{directory}=session_event(&mut session) else{panic!("link event")};assert_eq!(directory,destination);
        session.open_path(path).unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session) else{panic!("link open")};
        session.overwrite_at(file,0,b"link",301,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes:4,..}));
        session.read_at(alias,0,4).unwrap();let SessionEvent::Read(bytes)=session_event(&mut session) else{panic!("alias read")};assert_eq!(bytes,b"link");
        session.append(alias,b"tail",302,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes:4,..}));assert_eq!(session.len(file),session.len(alias));
        let writes=state.borrow().writes;session.link(root,"extent-probe",destination,name,303,0).unwrap();let mut rejected=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::Exists)=>{rejected=true;break;},_=>panic!("duplicate link")}}assert!(rejected);assert_eq!(state.borrow().writes,writes);
        session.fsync(destination).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Synced(_)));session.close(alias).unwrap();
    }
    for id in [file,root,folder]{session.close(id).unwrap();}assert!(session.release().is_ok());
    let path=save_image(&state.borrow(),"session-hardlinks");let check=std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
    assert!(check.status.success(),"{} {}",String::from_utf8_lossy(&check.stdout),String::from_utf8_lossy(&check.stderr));
    let stat=std::process::Command::new("debugfs").args(["-R","stat /extent-probe"]).arg(path).output().unwrap();assert!(String::from_utf8_lossy(&stat.stdout).contains("Links: 3"));
}
#[test]
fn link_limit_rejection_keeps_session_and_disk_unchanged() {
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);patch_inode(&state,|raw|raw[26..28].copy_from_slice(&65000u16.to_le_bytes()));
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session) else{panic!("root")};
    let before=state.borrow().stable.clone();let writes=state.borrow().writes;
    session.link(root,"extent-probe",root,"too-many",300,0).unwrap();let mut rejected=false;
    for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::TooManyLinks)=>{rejected=true;break;},_=>panic!("link limit")}}
    assert!(rejected);assert_eq!(state.borrow().writes,writes);assert_eq!(state.borrow().stable,before);
    session.read_at(file,0,1).unwrap();let SessionEvent::Read(bytes)=session_event(&mut session) else{panic!("read after rejection")};assert_eq!(bytes,b"R");
    session.close(file).unwrap();session.close(root).unwrap();assert!(session.release().is_ok());
}

fn make_survivor_link(disk:Disk)->Disk {
    let mut op=aluminos_ext4::Link::between(disk,2,b"extent-probe",2,b"survivor",200,0).unwrap();
    for _ in 0..10000{if let Some(done)=op.poll().unwrap(){return checkpoint(done);}}
    panic!("link setup timeout")
}
#[test]
fn unlink_name_and_decrement_are_atomic_across_crashes() {
    let (disk,state)=setup();let disk=make_survivor_link(clean_disk(disk));let old=state.borrow().stable.clone();
    let expected=read_contents(fresh_stable(old.clone()));
    let mut op=aluminos_ext4::Unlink::start(disk,2,b"extent-probe",300,0).unwrap();let mut cuts=Vec::new();let mut committed=None;
    for _ in 0..10000 {
        let done=op.poll().unwrap();let ack=done.is_some();cuts.push((state.borrow().stable.clone(),ack));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,ack));
        if ack{committed=done;break;}
    }
    let mut write=committed.unwrap().checkpoint().unwrap();let mut durable=None;
    for _ in 0..1000 {
        let done=write.poll().unwrap();cuts.push((state.borrow().stable.clone(),true));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,true));
        if done.is_some(){durable=done;break;}
    }
    let mut finish=durable.unwrap().finish().unwrap();let mut device=None;
    for _ in 0..1000 {
        let done=finish.poll().unwrap();cuts.push((state.borrow().stable.clone(),true));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,true));
        if let Some(done)=done{device=Some(done.into_device());break;}
    }
    assert_eq!(read_named(device.unwrap(),"/survivor"),expected);
    let new=state.borrow().stable.clone();let header=state.borrow().header.unwrap().0*8;
    let homes:Vec<u64>=new.keys().copied().filter(|s|!(*s>=header&&*s<header+8*67)&&*s!=2).collect();
    for (stable,ack) in cuts {
        let clean=stable[&2][96]&4==0;let (disk,reboot)=setup();reboot.borrow_mut().stable=stable;if !clean{drop(clean_disk(disk));}
        let recovered=reboot.borrow().stable.clone();assert_eq!(directory_name(recovered.clone(),b"survivor"),Ok(12));
        let removed=match directory_name(recovered.clone(),b"extent-probe"){Ok(12)=>false,Err(Error::NotFound)=>true,result=>panic!("bad unlink result {result:?}")};
        if ack{assert!(removed);}
        for &home in &homes{assert_eq!(block_contents(&recovered,home),block_contents(if removed{&new}else{&old},home),"unlink split at {home}");}
    }
    let path=save_image(&state.borrow(),"unlink");let check=std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
    assert!(check.status.success(),"{} {}",String::from_utf8_lossy(&check.stdout),String::from_utf8_lossy(&check.stderr));
    let stat=std::process::Command::new("debugfs").args(["-R","stat /survivor"]).arg(path).output().unwrap();assert!(String::from_utf8_lossy(&stat.stdout).contains("Links: 1"));
}
#[test]
fn session_unlink_preserves_open_aliases_until_the_last_close() {
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=make_survivor_link(clean_disk(disk));
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session) else{panic!("root")};
    session.unlink(root,"extent-probe",300,0).unwrap();let SessionEvent::Unlinked{directory}=session_event(&mut session) else{panic!("unlink event")};assert_eq!(directory,root);
    session.open_path("/extent-probe").unwrap();let mut missing=false;
    for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::NotFound)=>{missing=true;break;},_=>panic!("old name still present")}}assert!(missing);
    session.overwrite_at(file,0,b"live",301,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes:4,..}));
    session.open_path("/survivor").unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session) else{panic!("surviving name")};
    session.read_at(alias,0,4).unwrap();let SessionEvent::Read(bytes)=session_event(&mut session) else{panic!("surviving read")};assert_eq!(bytes,b"live");
    session.append(file,b"tail",303,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes:4,..}));assert_eq!(session.len(file),session.len(alias));
    session.unlink(root,"survivor",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
    session.read_at(file,0,4).unwrap();let SessionEvent::Read(bytes)=session_event(&mut session) else{panic!("unlinked read")};assert_eq!(bytes,b"live");
    session.fsync(root).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Synced(_)));
    let before=state.borrow().writes;session.close(file).unwrap();assert_eq!(state.borrow().writes,before);
    session.read_at(alias,0,4).unwrap();let SessionEvent::Read(bytes)=session_event(&mut session) else{panic!("last alias read")};assert_eq!(bytes,b"live");
    session.close(alias).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==alias));
    session.close(root).unwrap();assert!(session.release().is_ok());
    let path=save_image(&state.borrow(),"session-unlink");let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();
    assert!(check.status.success(),"{} {}",String::from_utf8_lossy(&check.stdout),String::from_utf8_lossy(&check.stderr));
}

#[test]
fn truncate_crash_recovery_keeps_size_bitmap_counters_and_data_in_one_transaction() {
    let (disk,state)=setup();let disk=clean_disk(disk);let old=state.borrow().stable.clone();
    let original=read_contents(fresh_stable(old.clone()));let expected=original[..8192+137].to_vec();
    let mut append=open_file(disk).truncate(8192+137,123456789,0).unwrap();let base=state.borrow().writes;
    let mut cuts=Vec::new();let mut committed=None;
    for _ in 0..10000 {
        let polls=state.borrow().polls;let done=append.poll().unwrap();assert!(state.borrow().polls<=polls+2);
        let ack=done.is_some();
        if state.borrow().writes>base {
            cuts.push((state.borrow().stable.clone(),ack));
            let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,ack));
        }
        if ack{committed=done;break;}
    }
    let mut write=committed.unwrap().checkpoint().unwrap();let mut durable=None;
    for _ in 0..1000 {
        let done=write.poll().unwrap();cuts.push((state.borrow().stable.clone(),true));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,true));
        if done.is_some(){durable=done;break;}
    }
    let mut finish=durable.unwrap().finish().unwrap();let mut final_disk=None;
    for _ in 0..1000 {
        let done=finish.poll().unwrap();cuts.push((state.borrow().stable.clone(),true));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,true));
        if let Some(done)=done{final_disk=Some(done.into_device());break;}
    }
    assert_eq!(read_contents(final_disk.unwrap()),expected);
    let new=state.borrow().stable.clone();let header=state.borrow().header.unwrap().0*8;
    let homes:Vec<u64>=new.keys().copied().filter(|s|!(*s>=header&&*s<header+72)&&*s!=2).collect();
    assert!(homes.len()>=5);let mut acknowledged=0;
    for (stable,ack) in cuts {
        let clean=stable[&2][96]&4==0;let (disk,reboot)=setup();reboot.borrow_mut().stable=stable;
        let disk=if clean{disk}else{clean_disk(disk)};
        let actual=read_contents(disk);assert!(actual==original||actual==expected);
        let accepted=actual==expected;
        for &home in &homes {
            assert_eq!(block_contents(&reboot.borrow().stable,home),block_contents(if accepted{&new}else{&old},home),"allocation metadata split at sector {home}");
        }
        if ack{assert!(accepted);acknowledged+=1;}
    }
    assert!(acknowledged>0);
}

#[test]
fn truncate_sparse_files_prunes_trees_and_preserves_content_for_linux() {
    for (name,size) in [("/extent-probe",0),("/extent-probe",1),("/extent-probe",4097),("/extent-probe",8192+137),("/root-full",4096),("/leaf-full",4096),("/index-full",8192+17)] {
        let (disk,state)=setup();let disk=clean_disk(disk);let before=state.borrow().stable.clone();
        let original=read_named(fresh_stable(before),name);let mut op=open_named(disk,name).truncate(size,123456789,321).unwrap();let mut done=None;
        for _ in 0..100000 {let polls=state.borrow().polls;let out=op.poll().unwrap();assert!(state.borrow().polls<=polls+2);if out.is_some(){done=out;break}}
        let disk=checkpoint(done.expect("truncate timeout"));assert!(matches!(op.poll(),Err(Error::State)));
        assert_eq!(read_named(disk,name),original[..size as usize]);
        let path=save_image(&state.borrow(),&format!("truncate-{}-{size}",name.trim_start_matches('/')));
        let check=std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
        assert!(check.status.success(),"{} {}",String::from_utf8_lossy(&check.stdout),String::from_utf8_lossy(&check.stderr));
        let cat=std::process::Command::new("debugfs").args(["-R",&format!("cat {name}")]).arg(&path).output().unwrap();assert_eq!(cat.stdout,original[..size as usize]);
    }
}
#[test]
fn truncate_then_append_reuses_space_without_exposing_old_tail() {
    let (disk,state)=setup();let disk=clean_disk(disk);let original=read_contents(fresh_stable(state.borrow().stable.clone()));
    let mut shrink=open_file(disk).truncate(137,123456789,0).unwrap();let mut done=None;
    for _ in 0..10000 {if let Some(out)=shrink.poll().unwrap(){done=Some(out);break}}
    let disk=checkpoint(done.unwrap());let mut grow=open_file(disk).append(&[b'Z';5000],123456790,0).unwrap();let mut done=None;
    for _ in 0..10000 {if let Some(out)=grow.poll().unwrap(){done=Some(out);break}}
    let disk=checkpoint(done.unwrap());let mut expected=original[..137].to_vec();expected.extend([b'Z';5000]);assert_eq!(read_contents(disk),expected);
    let path=save_image(&state.borrow(),"truncate-regrow");let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
}

#[test]
fn session_truncate_refreshes_aliases_and_keeps_owner_on_rejected_size() {
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,first)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_inode(12).unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session)else{panic!("open")};
    session.read_at(alias,65536,4096).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(_)));
    let writes=state.borrow().writes;
    assert_eq!(session.truncate(first,u64::MAX,300,0),Err(Error::Unsupported));assert_eq!(state.borrow().writes,writes);
    for size in [8192+137,137,0] {
        session.truncate(first,size,300,0).unwrap();assert_eq!(session.close(alias),Err(Error::State));
        let SessionEvent::Truncated{file,size:actual}=session_event(&mut session)else{panic!("truncate")};assert_eq!(file,first);assert_eq!(actual,size);
        assert_eq!(session.len(alias),Ok(size));assert!(state.borrow().volatile.is_empty());
        session.read_at(alias,size,1).unwrap();let SessionEvent::Read(bytes)=session_event(&mut session)else{panic!("read")};assert!(bytes.is_empty());
    }
    session.append(alias,b"new",301,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes:3,..}));
    session.read_at(first,0,3).unwrap();let SessionEvent::Read(bytes)=session_event(&mut session)else{panic!("read")};assert_eq!(bytes,b"new");
    session.close(first).unwrap();session.close(alias).unwrap();assert!(session.release().is_ok());
    let path=save_image(&state.borrow(),"session-truncate");let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
}

#[test]
fn truncate_flush_failure_poisons_session_without_acknowledgement() {
    use aluminos_ext4::ReadSession;
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,id)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.truncate(id,137,300,0).unwrap();state.borrow_mut().fail_flush=true;
    let mut error=None;for _ in 0..10000{match session.poll(){Ok(None)=>{},Ok(Some(_))=>panic!("acknowledged failed truncate"),Err(e)=>{error=Some(e);break}}}
    assert!(error.is_some());assert_eq!(session.read_at(id,0,1),Err(Error::State));assert!(session.release().is_err());
}
#[test]
fn truncate_preparation_read_failure_never_changes_storage() {
    let (disk,state)=setup();let disk=clean_disk(disk);let mut op=open_file(disk).truncate(0,300,0).unwrap();let before=state.borrow().stable.clone();let writes=state.borrow().writes;
    state.borrow_mut().fail_read=true;
    let mut error=None;for _ in 0..100{match op.poll(){Ok(None)=>{},Ok(Some(_))=>panic!("commit after failed read"),Err(e)=>{error=Some(e);break}}}
    assert!(error.is_some());assert_eq!(state.borrow().writes,writes);assert_eq!(state.borrow().stable,before);
}

#[test]
fn last_unlink_reclaims_inode_and_all_blocks_atomically_across_crashes() {
    let (disk,state)=setup();let disk=clean_disk(disk);let old=state.borrow().stable.clone();
    let expected=read_contents(fresh_stable(old.clone()));
    let mut op=aluminos_ext4::Unlink::start(disk,2,b"extent-probe",123456789,0).unwrap();let mut cuts=Vec::new();let mut committed=None;
    for _ in 0..10000 {
        let done=op.poll().unwrap();let ack=done.is_some();cuts.push((state.borrow().stable.clone(),ack));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,ack));
        if ack{committed=done;break;}
    }
    let mut write=committed.unwrap().checkpoint().unwrap();let mut durable=None;
    for _ in 0..1000 {
        let done=write.poll().unwrap();cuts.push((state.borrow().stable.clone(),true));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,true));
        if done.is_some(){durable=done;break;}
    }
    let mut finish=durable.unwrap().finish().unwrap();let mut device=None;
    for _ in 0..1000 {
        let done=finish.poll().unwrap();cuts.push((state.borrow().stable.clone(),true));
        let mut early=state.borrow().stable.clone();merge_writes(&mut early,state.borrow().volatile.clone());cuts.push((early,true));
        if let Some(done)=done{device=Some(done.into_device());break;}
    }
    drop(device.unwrap());
    assert_eq!(directory_name(state.borrow().stable.clone(),b"extent-probe"),Err(Error::NotFound));
    let new=state.borrow().stable.clone();let header=state.borrow().header.unwrap().0*8;
    let homes:Vec<u64>=new.keys().copied().filter(|s|!(*s>=header&&*s<header+8*67)&&*s!=2).collect();
    for (stable,ack) in cuts {
        let clean=stable[&2][96]&4==0;let (disk,reboot)=setup();reboot.borrow_mut().stable=stable;if !clean{drop(clean_disk(disk));}
        let recovered=reboot.borrow().stable.clone();
        let removed=match directory_name(recovered.clone(),b"extent-probe"){Ok(12)=>false,Err(Error::NotFound)=>true,result=>panic!("bad unlink result {result:?}")};
        if ack{assert!(removed);}
        if !removed{assert_eq!(read_contents(fresh_stable(recovered.clone())),expected);}
        for &home in &homes{assert_eq!(block_contents(&recovered,home),block_contents(if removed{&new}else{&old},home),"unlink split at {home}");}
    }
    let path=save_image(&state.borrow(),"last-unlink");let check=std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
    assert!(check.status.success(),"{} {}",String::from_utf8_lossy(&check.stdout),String::from_utf8_lossy(&check.stderr));
}

#[test]
fn closed_last_unlink_releases_deep_tree_and_leaves_other_files_unchanged() {
    for name in ["root-full","leaf-full","index-full"] {
        let (disk,state)=setup();let disk=clean_disk(disk);let original=read_contents(fresh_stable(state.borrow().stable.clone()));
        let mut op=aluminos_ext4::Unlink::start(disk,2,name.as_bytes(),123456789,0).unwrap();let mut done=None;
        for _ in 0..100000{if let Some(out)=op.poll().unwrap(){done=Some(out);break}}
        let disk=checkpoint(done.expect("last unlink timeout"));assert_eq!(read_contents(disk),original);
        assert_eq!(directory_name(state.borrow().stable.clone(),name.as_bytes()),Err(Error::NotFound));
        let path=save_image(&state.borrow(),&format!("last-unlink-{name}"));let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
    }
}
#[test]
fn session_last_unlink_waits_until_every_alias_is_closed() {
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_inode(12).unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session)else{panic!("alias")};
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.unlink(root,"extent-probe",123456789,0).unwrap();let SessionEvent::Unlinked{directory}=session_event(&mut session)else{panic!("unlink")};assert_eq!(directory,root);
    let before=state.borrow().writes;session.close(file).unwrap();assert_eq!(state.borrow().writes,before);
    session.read_at(alias,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(bytes) if bytes==b"RRRR"));
    session.close(alias).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==alias));
    session.open_path("/extent-probe").unwrap();let mut missing=false;
    for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::NotFound)=>{missing=true;break},_=>panic!("deleted name")}}assert!(missing);
    session.fsync(root).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Synced(_)));session.close(root).unwrap();assert!(session.release().is_ok());
    let path=save_image(&state.borrow(),"session-last-unlink");let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
}

#[test]
fn recovery_checks_deferred_inode_bitmap_before_publishing_clean_state() {
    let (disk,state)=setup();let durable=durable(disk);
    let group=block_contents(&state.borrow().stable,8);
    let bitmap=u64::from(u32::from_le_bytes(group[4..8].try_into().unwrap()))|(u64::from(u32::from_le_bytes(group[36..40].try_into().unwrap()))<<32);
    let mut bytes=block_contents(&state.borrow().stable,bitmap*8);bytes[100]^=1;
    persist(&mut state.borrow_mut().stable,bitmap*8,bytes);
    let writes=state.borrow().writes;let mut finish=durable.finish().unwrap();let mut error=None;
    for _ in 0..1000{match finish.poll(){Ok(None)=>{},Ok(Some(_))=>panic!("clean state with invalid deferred bitmap"),Err(e)=>{error=Some(e);break}}}
    assert_eq!(error,Some(Error::Corrupt));assert_eq!(state.borrow().writes,writes);
}

fn orphan_disk(stable:BTreeMap<u64,Vec<u8>>)->(Disk,Rc<RefCell<State>>) {
    let (mut disk,state)=setup();disk.file=File::open(std::env::var_os("ALUMINOS_EXT4_ORPHAN_IMAGE").unwrap()).unwrap();state.borrow_mut().stable=stable;(disk,state)
}
fn dirty_checkpoint(disk:Disk)->aluminos_ext4::DirtyCheckpoint<Disk> {
    let mut finish=durable(disk).keep_dirty().unwrap();
    for _ in 0..100 {if let Some(done)=finish.poll().unwrap(){assert!(matches!(finish.poll(),Err(Error::State)));return done;}}
    panic!("dirty checkpoint timeout")
}
#[test]
fn orphan_replay_cannot_publish_clean_mount_and_checkpoint_preserves_chain() {
    let (disk,state)=orphan_disk(BTreeMap::new());let done=durable(disk);
    assert_eq!(done.replayed_blocks(),1);let original=done.recovery_superblock().to_vec();
    assert!(matches!(done.finish(),Err(Error::Unsupported)));
    assert_eq!(state.borrow().writes,1);assert_eq!(state.borrow().flushes,1);
    let (disk,state)=orphan_disk(BTreeMap::new());let done=dirty_checkpoint(disk);
    assert_eq!(done.superblock(),original);assert_eq!(state.borrow().writes,2);assert_eq!(state.borrow().flushes,2);
    assert!(!state.borrow().completed.contains(&2));assert!(state.borrow().volatile.is_empty());
    // The typed result permits inspection, never clean admission. Replaying the
    // now empty journal must remain repeatable without losing the orphan head.
    let disk=done.into_device();let mut scan=aluminos_ext4::InspectOrphans::start(disk,64).unwrap();let mut chain=None;
    for _ in 0..100 {if let Some(done)=scan.poll().unwrap(){chain=Some(done);break;}}
    let chain=chain.unwrap();assert_eq!(chain.inodes().iter().map(|i|i.number).collect::<Vec<_>>(),vec![14,13,12]);
    let image=capture(chain.into_device());assert_eq!(image.plan(8).unwrap().block_count(),0);
    let (disk,_)=orphan_disk(state.borrow().stable.clone());let done=dirty_checkpoint(disk);assert_eq!(done.superblock(),original);
    let mut probe=aluminos_ext4::Probe::start(done.into_device()).unwrap();let mut rejected=false;
    for _ in 0..10 {match probe.poll(){Ok(None)=>{},Err(Error::Unsupported)=>{rejected=true;break},_=>panic!("orphan checkpoint allowed mount")}}assert!(rejected);
}
#[test]
fn dirty_checkpoint_errors_never_return_an_owner() {
    for failure in 0..4 {
        let (disk,state)=orphan_disk(BTreeMap::new());let done=durable(disk);let mut finish=done.keep_dirty().unwrap();
        {let mut s=state.borrow_mut();s.fail_read=failure==0;s.fail_write=failure==1;s.fail_flush=failure==2;s.wrong_identity=failure==3;}
        let mut failed=false;for _ in 0..100 {match finish.poll(){Ok(None)=>{},Err(_)=>{failed=true;break},Ok(Some(_))=>panic!("published failed checkpoint")}}
        assert!(failed);assert!(matches!(finish.poll(),Err(Error::State)));assert!(!state.borrow().completed.contains(&2));
        let (disk,_)=orphan_disk(state.borrow().stable.clone());let done=dirty_checkpoint(disk);assert_eq!(u32::from_le_bytes(done.superblock()[232..236].try_into().unwrap()),14);
    }
}
#[test]
fn dirty_checkpoint_power_cuts_never_clear_orphans_or_lose_replay() {
    let (disk,state)=orphan_disk(BTreeMap::new());let done=durable(disk);let original=done.recovery_superblock().to_vec();
    let replayed=state.borrow().stable.clone();assert_eq!(replayed.len(),1);assert!(replayed.values().all(|b|b==&vec![b'R';4096]));
    let mut finish=done.keep_dirty().unwrap();let mut cuts=Vec::new();let mut complete=false;
    for _ in 0..100 {
        let done=finish.poll().unwrap();let s=state.borrow();cuts.push(s.stable.clone());
        let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push(early);
        if done.is_some(){complete=true;break;}
    }
    assert!(complete);
    for stable in cuts {let (disk,state)=orphan_disk(stable);let done=dirty_checkpoint(disk);assert_eq!(done.superblock(),original);
        for (sector,bytes) in &replayed {assert_eq!(state.borrow().stable.get(sector),Some(bytes));}
    }
}
#[test]
fn linux_recovers_orphans_after_native_dirty_checkpoint_without_metadata_repairs() {
    let (disk,state)=orphan_disk(BTreeMap::new());let _done=dirty_checkpoint(disk);
    let source=std::path::PathBuf::from(std::env::var_os("ALUMINOS_EXT4_ORPHAN_IMAGE").unwrap());
    let output=source.parent().unwrap().join(format!("native-orphan-checkpoint-{}.raw",std::process::id()));
    copy_image(&source,&output);
    use std::io::Write;
    let mut image=std::fs::OpenOptions::new().write(true).open(&output).unwrap();
    for (&sector,bytes) in &state.borrow().stable {image.seek(SeekFrom::Start(sector*512)).unwrap();image.write_all(bytes).unwrap();}
    image.sync_all().unwrap();drop(image);
    let cat=|path:&std::path::Path|std::process::Command::new("debugfs").args(["-R","cat /leaf-full"]).arg(path).output().unwrap().stdout;
    let expected=cat(&source);
    let check=std::process::Command::new("e2fsck").arg("-fy").arg(&output).output().unwrap();
    let log=[check.stdout,check.stderr].concat();std::fs::write(output.with_extension("recovery.log"),&log).unwrap();
    let text=String::from_utf8_lossy(&log);assert!(matches!(check.status.code(),Some(0|1)),"{text}");
    assert!(!text.to_lowercase().contains("corrupt")&&!text.contains("Fix?")&&!text.contains("differences:"),"{text}");
    for number in [12,13,14] {assert!(text.contains(&format!("Clearing orphaned inode {number}")),"{text}");}
    let check=std::process::Command::new("e2fsck").arg("-fn").arg(&output).output().unwrap();
    let log=[check.stdout,check.stderr].concat();std::fs::write(output.with_extension("fsck.log"),&log).unwrap();assert!(check.status.success(),"{}",String::from_utf8_lossy(&log));
    assert_eq!(cat(&output),expected);
}

fn resume_dirty(done:aluminos_ext4::Committed<Disk>)->aluminos_ext4::DirtyCheckpoint<Disk>{
    let mut replay=done.checkpoint().unwrap();let mut durable=None;
    for _ in 0..100 {if let Some(done)=replay.poll().unwrap(){durable=Some(done);break;}}
    let mut finish=durable.unwrap().keep_dirty().unwrap();
    for _ in 0..100 {if let Some(done)=finish.poll().unwrap(){return done;}}panic!("dirty commit checkpoint timeout")
}
#[test]
fn dirty_owner_reuses_journal_without_superblock_writes_or_clean_transition(){
    let (disk,state)=orphan_disk(BTreeMap::new());let mut owner=dirty_checkpoint(disk);let original=owner.superblock().to_vec();
    let target=*state.borrow().stable.iter().find(|(_,v)|v==&&vec![b'R';4096]).unwrap().0;
    for value in [b'S',b'T',b'U'] {
        let flushes=state.borrow().flushes;
        let mut op=owner.commit(&[aluminos_ext4::journal::JournalBlock{block:target/8,bytes:[value;4096]}],200,0).unwrap();let mut committed=None;
        for _ in 0..100 {if let Some(done)=op.poll().unwrap(){committed=Some(done);break;}}
        assert_eq!(state.borrow().flushes,flushes+2); // pipelined header+body FLUSH, then commit FLUSH
        owner=resume_dirty(committed.unwrap());assert_eq!(owner.superblock(),original);
        assert_eq!(state.borrow().stable[&target],vec![value;4096]);assert!(!state.borrow().completed.contains(&2));
    }
    let (disk,_)=orphan_disk(state.borrow().stable.clone());let done=dirty_checkpoint(disk);assert_eq!(done.superblock(),original);
}
#[test]
fn dirty_primary_and_data_commit_survive_every_completion_cut_atomically(){
    let (mut disk,state)=orphan_disk(BTreeMap::new());let mut primary=[0;4096];disk.file.read_exact(&mut primary).unwrap();
    let owner=dirty_checkpoint(disk);let before=owner.superblock().to_vec();primary[1024..2048].copy_from_slice(&before);
    let sb=&mut primary[1024..2048];sb[48..52].copy_from_slice(&345678u32.to_le_bytes());let sum=crc(!0,&sb[..1020]);sb[1020..].copy_from_slice(&sum.to_le_bytes());
    let after=primary[1024..2048].to_vec();let target=*state.borrow().stable.iter().find(|(_,v)|v==&&vec![b'R';4096]).unwrap().0;
    let blocks=[aluminos_ext4::journal::JournalBlock{block:0,bytes:primary},aluminos_ext4::journal::JournalBlock{block:target/8,bytes:[b'S';4096]}];
    let mut commit=owner.commit(&blocks,200,0).unwrap();let mut cuts=Vec::new();let mut committed=None;
    for _ in 0..100 {let done=commit.poll().unwrap();let s=state.borrow();cuts.push((s.stable.clone(),done.is_some()));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,done.is_some()));if done.is_some(){committed=done;break;}}
    let mut checkpoint=committed.unwrap().checkpoint().unwrap();let mut durable=None;
    for _ in 0..100 {let done=checkpoint.poll().unwrap();let s=state.borrow();cuts.push((s.stable.clone(),true));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,true));if done.is_some(){durable=done;break;}}
    let mut finish=durable.unwrap().keep_dirty().unwrap();let mut complete=false;
    for _ in 0..100 {let done=finish.poll().unwrap();let s=state.borrow();cuts.push((s.stable.clone(),true));if done.is_some(){complete=true;break;}}assert!(complete);
    for (stable,acked) in cuts {let (disk,state)=orphan_disk(stable);let done=dirty_checkpoint(disk);let new=done.superblock()==after;
        assert!(new||done.superblock()==before);assert!(!acked||new,"acknowledged transaction lost");
        assert_eq!(state.borrow().stable[&target],vec![if new{b'S'}else{b'R'};4096]);assert_eq!(u32::from_le_bytes(done.superblock()[232..236].try_into().unwrap()),14);
    }
}
#[test]
fn dirty_transaction_rejects_clean_or_changed_geometry_before_writing(){
    for mode in 0..3 {
        let (mut disk,state)=orphan_disk(BTreeMap::new());let mut primary=[0;4096];disk.file.read_exact(&mut primary).unwrap();
        let owner=dirty_checkpoint(disk);primary[1024..2048].copy_from_slice(owner.superblock());let sb=&mut primary[1024..2048];
        match mode {0=>sb[96]&=!4,1=>sb[104]^=1,_=>sb[1020]^=1}
        if mode!=2 {let sum=crc(!0,&sb[..1020]);sb[1020..].copy_from_slice(&sum.to_le_bytes());}
        let writes=state.borrow().writes;assert!(owner.commit(&[aluminos_ext4::journal::JournalBlock{block:0,bytes:primary}],200,0).is_err());assert_eq!(state.borrow().writes,writes);
    }
}
#[test]
fn resumed_transaction_io_errors_keep_previous_checkpoint_recoverable(){
    for mode in 0..3 {
        let (disk,state)=orphan_disk(BTreeMap::new());let owner=dirty_checkpoint(disk);let before=owner.superblock().to_vec();
        let target=*state.borrow().stable.iter().find(|(_,v)|v==&&vec![b'R';4096]).unwrap().0;
        let mut op=owner.commit(&[aluminos_ext4::journal::JournalBlock{block:target/8,bytes:[b'S';4096]}],200,0).unwrap();
        {let mut s=state.borrow_mut();s.fail_write=mode==0;s.fail_flush=mode==1;s.wrong_identity=mode==2;}
        let mut failed=false;for _ in 0..100 {match op.poll(){Ok(None)=>{},Err(_)=>{failed=true;break},Ok(Some(_))=>panic!("failed transaction acknowledged")}}
        assert!(failed);assert!(matches!(op.poll(),Err(Error::State)));assert!(!state.borrow().completed.contains(&2));
        let (disk,state)=orphan_disk(state.borrow().stable.clone());let owner=dirty_checkpoint(disk);assert_eq!(owner.superblock(),before);assert_eq!(state.borrow().stable[&target],vec![b'R';4096]);
    }
}

fn reclaim_head(owner:aluminos_ext4::DirtyCheckpoint<Disk>)->aluminos_ext4::Committed<Disk>{
    let mut op=aluminos_ext4::ReclaimOrphan::start(owner,64,123456789,123).unwrap();
    for _ in 0..10000 {if let Some(done)=op.poll().unwrap(){assert!(matches!(op.poll(),Err(Error::State)));return done;}}panic!("orphan reclamation timeout")
}
fn clear_orphans(disk:Disk)->Disk{
    let mut owner=dirty_checkpoint(disk);
    for _ in 0..4 {
        if u32::from_le_bytes(owner.superblock()[232..236].try_into().unwrap())==0{return clean_disk(owner.into_device())}
        owner=resume_dirty(reclaim_head(owner));
    }panic!("orphan chain did not shorten")
}
#[test]
fn native_journal_reclaims_whole_orphan_chain_and_linux_accepts_clean_image(){
    let (disk,state)=orphan_disk(BTreeMap::new());let disk=clear_orphans(disk);assert!(!disk.state.borrow().stable.is_empty());
    let source=std::path::PathBuf::from(std::env::var_os("ALUMINOS_EXT4_ORPHAN_IMAGE").unwrap());
    let output=source.parent().unwrap().join(format!("native-orphan-reclaimed-{}.raw",std::process::id()));copy_image(&source,&output);
    use std::io::Write;let mut image=std::fs::OpenOptions::new().write(true).open(&output).unwrap();
    for (&sector,bytes) in &state.borrow().stable{image.seek(SeekFrom::Start(sector*512)).unwrap();image.write_all(bytes).unwrap();}image.sync_all().unwrap();drop(image);
    let check=std::process::Command::new("e2fsck").arg("-fn").arg(&output).output().unwrap();let log=[check.stdout,check.stderr].concat();std::fs::write(output.with_extension("fsck.log"),&log).unwrap();assert!(check.status.success(),"{}",String::from_utf8_lossy(&log));
    let cat=|path:&std::path::Path|std::process::Command::new("debugfs").args(["-R","cat /leaf-full"]).arg(path).output().unwrap().stdout;assert_eq!(cat(&output),cat(&source));
    let mut old=File::open(source).unwrap();old.seek(SeekFrom::Start(1024)).unwrap();let mut sb=[0;1024];old.read_exact(&mut sb).unwrap();let clean=&state.borrow().stable[&2];assert_eq!(u32::from_le_bytes(clean[16..20].try_into().unwrap()),u32::from_le_bytes(sb[16..20].try_into().unwrap())+3);assert_eq!(&clean[232..236],&[0;4]);
}
#[test]
fn orphan_head_reclamation_is_atomic_at_each_io_completion(){
    let (disk,state)=orphan_disk(BTreeMap::new());let owner=dirty_checkpoint(disk);let initial=u32::from_le_bytes(owner.superblock()[16..20].try_into().unwrap());
    let mut op=aluminos_ext4::ReclaimOrphan::start(owner,64,123456789,0).unwrap();let mut cuts=Vec::new();let mut committed=None;
    for _ in 0..1000 {let done=op.poll().unwrap();let s=state.borrow();if s.writes>2{cuts.push((s.stable.clone(),done.is_some()));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,done.is_some()));}if done.is_some(){committed=done;break;}}
    let mut checkpoint=committed.unwrap().checkpoint().unwrap();let mut durable=None;
    for _ in 0..1000 {let done=checkpoint.poll().unwrap();let s=state.borrow();cuts.push((s.stable.clone(),true));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,true));if done.is_some(){durable=done;break;}}
    let mut finish=durable.unwrap().keep_dirty().unwrap();let mut complete=false;
    for _ in 0..1000 {let done=finish.poll().unwrap();cuts.push((state.borrow().stable.clone(),true));if done.is_some(){complete=true;break;}}assert!(complete);
    for (stable,acked) in cuts {
        let (disk,_)=orphan_disk(stable);let owner=dirty_checkpoint(disk);let head=u32::from_le_bytes(owner.superblock()[232..236].try_into().unwrap());assert!(head==14||head==13);assert!(!acked||head==13);
        let free=u32::from_le_bytes(owner.superblock()[16..20].try_into().unwrap());assert_eq!(free,initial+u32::from(head==13));
        let mut scan=aluminos_ext4::InspectOrphans::start(owner.into_device(),64).unwrap();let mut chain=None;
        for _ in 0..100{if let Some(done)=scan.poll().unwrap(){chain=Some(done);break;}}
        assert_eq!(chain.unwrap().inodes().iter().map(|i|i.number).collect::<Vec<_>>(),if head==14{vec![14,13,12]}else{vec![13,12]});
    }
}
#[test]
fn orphan_cleanup_limits_and_io_failures_never_publish_partial_success(){
    for mode in 0..5 {
        let (disk,state)=orphan_disk(BTreeMap::new());let owner=dirty_checkpoint(disk);let writes=state.borrow().writes;
        let mut op=aluminos_ext4::ReclaimOrphan::start(owner,if mode==0{2}else{64},if mode==1{0}else{123456789},0).unwrap();
        {let mut s=state.borrow_mut();s.fail_read=mode==2;s.fail_write=mode==3;s.fail_flush=mode==4;}
        let mut failed=false;for _ in 0..1000 {match op.poll(){Ok(None)=>{},Err(_)=>{failed=true;break},Ok(Some(_))=>panic!("failed reclaim acknowledged")}}
        assert!(failed);assert!(matches!(op.poll(),Err(Error::State)));if mode<=2{assert_eq!(state.borrow().writes,writes);}
        let (disk,_)=orphan_disk(state.borrow().stable.clone());let owner=dirty_checkpoint(disk);assert_eq!(u32::from_le_bytes(owner.superblock()[232..236].try_into().unwrap()),14);
    }
}

#[test]
fn retained_unlink_atomically_moves_name_to_orphan_chain_without_freeing_data(){
    let (disk,state)=setup();let disk=clean_disk(disk);let old=state.borrow().stable.clone();let expected=read_contents(fresh_stable(old.clone()));
    let mut op=aluminos_ext4::Unlink::retaining(disk,2,b"extent-probe",12,123456789,0).unwrap();let mut cuts=Vec::new();let mut committed=None;
    for _ in 0..10000 {let done=op.poll().unwrap();let s=state.borrow();cuts.push((s.stable.clone(),done.is_some()));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,done.is_some()));if done.is_some(){committed=done;break;}}
    let mut checkpoint=committed.unwrap().checkpoint().unwrap();let mut durable=None;
    for _ in 0..1000 {let done=checkpoint.poll().unwrap();let s=state.borrow();cuts.push((s.stable.clone(),true));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,true));if done.is_some(){durable=done;break;}}
    let mut finish=durable.unwrap().keep_dirty().unwrap();let mut owner=None;
    for _ in 0..1000 {let done=finish.poll().unwrap();cuts.push((state.borrow().stable.clone(),true));if done.is_some(){owner=done;break;}}
    let owner=owner.unwrap();assert_eq!(u32::from_le_bytes(owner.superblock()[232..236].try_into().unwrap()),12);
    assert_eq!(&owner.superblock()[12..20],&old[&2][12..20]); // no allocation released
    let new=state.borrow().stable.clone();let header=state.borrow().header.unwrap().0*8;
    let homes:Vec<u64>=new.keys().copied().filter(|s|!(*s>=header&&*s<header+8*67)&&*s!=2&&*s!=0).collect();
    // Parent and target share one inode-table page in this fixture.
    assert!(homes.len()>=2);
    for (stable,acked) in cuts {
        let clean=stable[&2][96]&4==0;let (disk,reboot)=setup();reboot.borrow_mut().stable=stable;
        let removed=if clean {false}else{let checkpoint=dirty_checkpoint(disk);u32::from_le_bytes(checkpoint.superblock()[232..236].try_into().unwrap())==12};
        assert!(!acked||removed);
        for &home in &homes{assert_eq!(block_contents(&reboot.borrow().stable,home),block_contents(if removed{&new}else{&old},home),"orphan namespace split at {home}");}
    }
    let path=save_image(&state.borrow(),"retained-unlink");
    let cat=std::process::Command::new("debugfs").args(["-R","cat <12>"]).arg(&path).output().unwrap();assert_eq!(cat.stdout,expected);
    let stat=std::process::Command::new("debugfs").args(["-R","stat /extent-probe"]).arg(&path).output().unwrap();assert!(String::from_utf8_lossy(&stat.stderr).contains("File not found"));
    let owner=resume_dirty(reclaim_head(owner));let disk=clean_disk(owner.into_device());drop(disk);
    let path=save_image(&state.borrow(),"retained-unlink-reclaimed");let check=std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();assert!(check.status.success(),"{} {}",String::from_utf8_lossy(&check.stdout),String::from_utf8_lossy(&check.stderr));
}
#[test]
fn retained_unlink_rejects_wrong_inode_and_transport_errors_without_ack(){
    for mode in 0..5 {
        let (disk,state)=setup();let disk=clean_disk(disk);let writes=state.borrow().writes;let before=state.borrow().stable.clone();
        let mut op=aluminos_ext4::Unlink::retaining(disk,2,b"extent-probe",if mode==0{13}else{12},123456789,0).unwrap();
        {let mut s=state.borrow_mut();s.fail_read=mode==1;s.fail_write=mode==2;s.fail_flush=mode==3;s.wrong_identity=mode==4;}
        let mut failed=false;for _ in 0..10000{match op.poll(){Ok(None)=>{},Err(_)=>{failed=true;break},Ok(Some(_))=>panic!("invalid retained unlink acknowledged")}}assert!(failed);assert!(matches!(op.poll(),Err(Error::State)));
        if mode<=1{assert_eq!(state.borrow().writes,writes);}assert_eq!(state.borrow().stable,before);
    }
}
#[test]
fn orphan_session_rejects_unsupported_mutations_without_losing_live_handles(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
    let writes=state.borrow().writes;
    assert_eq!(session.append(file,b"",123456790,0),Err(Error::Unsupported));assert_eq!(session.truncate(file,u64::MAX,123456790,0),Err(Error::Unsupported));
    assert_eq!(session.open_inode(12),Err(Error::NotFound));session.unlink(root,"lost+found",123456790,0).unwrap();let mut rejected=false;for _ in 0..1000{match session.poll(){Ok(None)=>{},Err(Error::Unsupported)=>{rejected=true;break},_=>panic!("closed unlink unexpectedly admitted")}}assert!(rejected);assert_eq!(state.borrow().writes,writes);
    session.read_at(file,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(bytes) if bytes==b"RRRR"));
    session.fdatasync(file).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Synced(id) if id==file));
    session.close(file).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==file));session.close(root).unwrap();assert!(session.release().is_ok());
}
#[test]
fn failed_orphan_close_does_not_acknowledge_or_return_a_clean_device(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
    state.borrow_mut().fail_flush=true;session.close(file).unwrap();let mut failed=false;
    for _ in 0..10000 {match session.poll(){Ok(None)=>{},Err(_)=>{failed=true;break},Ok(Some(_))=>panic!("failed close acknowledged")}}assert!(failed);assert!(session.release().is_err());
    let disk=fresh_stable(state.borrow().stable.clone());drop(clear_orphans(disk));
}
#[test]
fn live_orphan_owner_resolves_other_paths_and_deleted_name_stays_absent(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let expected=read_named(fresh_stable(state.borrow().stable.clone()),"/lost+found/nested");
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));let writes=state.borrow().writes;
    for path in ["/extent-probe","/lost+found/missing"] {
        session.open_path(path).unwrap();let mut absent=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::NotFound)=>{absent=true;break},_=>panic!("missing path opened")}}assert!(absent);
    }
    let mut opened=Vec::new();
    for path in ["/","/lost+found"]{session.open_directory(path).unwrap();let SessionEvent::Opened(id,_)=session_event(&mut session)else{panic!("directory")};opened.push(id);}
    session.open_path("/lost+found/nested").unwrap();let SessionEvent::Opened(nested,_)=session_event(&mut session)else{panic!("nested")};opened.push(nested);
    session.open_inode(13).unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session)else{panic!("inode alias")};opened.push(alias);
    for id in [nested,alias]{for offset in [0u64,65536]{session.read_at(id,offset,65536).unwrap();let SessionEvent::Read(bytes)=session_event(&mut session)else{panic!("nested read")};assert_eq!(bytes,expected[offset as usize..expected.len().min(offset as usize+65536)]);}}
    assert_eq!(state.borrow().writes,writes);
    session.read_at(file,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==b"RRRR"));
    session.close(file).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==file));
    // Handles opened under dirty authority remain usable after clean close.
    session.read_at(nested,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==expected[..4]));
    for id in opened{session.close(id).unwrap();}session.close(root).unwrap();assert!(session.release().is_ok());
}
#[test]
fn fresh_inode_admission_detects_changed_disk_authority_without_publishing_a_handle(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,_file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
    session.path_metadata("/lost+found/nested",true).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Metadata(_)));
    let stable=state.borrow().stable.clone();let writes=state.borrow().writes;let mut sb=stable[&2].clone();sb[48]^=1;let sum=crc(!0,&sb[..1020]);sb[1020..].copy_from_slice(&sum.to_le_bytes());persist(&mut state.borrow_mut().stable,2,sb);
    // External writes violate exclusive mounted ownership. A warm namespace
    // snapshot cannot observe them; explicit fresh admission must still reject
    // disk authority that disagrees with the retained journal before writes.
    session.open_inode(2).unwrap();let mut failed=false;
    for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::Corrupt)=>{failed=true;break},_=>panic!("stale journal authority accepted")}}assert!(failed);assert_eq!(state.borrow().writes,writes);assert!(session.release().is_err());
    drop(clear_orphans(fresh_stable(stable)));
}
#[test]
fn live_owner_overwrites_orphan_and_neighbor_with_coherent_aliases(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_inode(12).unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session)else{panic!("alias")};
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
    session.open_path("/lost+found/nested").unwrap();let SessionEvent::Opened(neighbor,_)=session_event(&mut session)else{panic!("neighbor")};
    for (id,bytes) in [(file,&b"orphan"[..]),(neighbor,&b"linked"[..]),(alias,&b"second"[..])]{
        session.overwrite_at(id,17,bytes,123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{file:f,bytes:6,..} if f==id));
        session.fsync(id).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Synced(f) if f==id));
    }
    for id in [file,alias]{session.read_at(id,17,6).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==b"second"));}
    session.close(file).unwrap();session.close(alias).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==alias));
    session.read_at(neighbor,17,6).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==b"linked"));
    session.close(neighbor).unwrap();session.close(root).unwrap();assert!(session.release().is_ok());
    let path=save_image(&state.borrow(),"live-owner-write");let check=std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();assert!(check.status.success(),"{:?}",check);
    let cat=std::process::Command::new("debugfs").args(["-R","cat /lost+found/nested"]).arg(path).output().unwrap();assert_eq!(&cat.stdout[17..23],b"linked");
}
#[test]
fn acknowledged_live_write_survives_restart_and_orphan_cleanup(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,_file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
    session.open_path("/lost+found/nested").unwrap();let SessionEvent::Opened(neighbor,_)=session_event(&mut session)else{panic!("neighbor")};
    session.overwrite_at(neighbor,0,b"durable",123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
    let stable=state.borrow().stable.clone();drop(session); // open orphan dies with the owner
    let disk=clear_orphans(fresh_stable(stable));let bytes=read_named(disk,"/lost+found/nested");assert_eq!(&bytes[..7],b"durable");
}
#[test]
fn failed_live_write_never_returns_written_or_a_reusable_session(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for flush in [false,true] {
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
        {let mut s=state.borrow_mut();s.fail_flush=flush;s.fail_write=!flush;}
        session.overwrite_at(file,0,b"unacked",123456790,0).unwrap();let mut failed=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(_)=>{failed=true;break},Ok(Some(_))=>panic!("failed live write acknowledged")}}assert!(failed);assert!(session.release().is_err());
        drop(clear_orphans(fresh_stable(state.borrow().stable.clone())));
    }
}
#[test]
fn live_truncate_updates_aliases_and_neighbor_allocations_then_closes_cleanly(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let expected=read_named(fresh_stable(state.borrow().stable.clone()),"/lost+found/nested");
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_inode(12).unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session)else{panic!("alias")};session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));session.open_path("/lost+found/nested").unwrap();let SessionEvent::Opened(neighbor,_)=session_event(&mut session)else{panic!("neighbor")};
    for (id,size) in [(file,8192+137),(neighbor,8192+77),(alias,1)] {
        session.truncate(id,size,123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Truncated{file:f,size:s} if f==id&&s==size));
        if id!=neighbor{assert_eq!(session.len(file),Ok(size));assert_eq!(session.len(alias),Ok(size));}
    }
    session.read_at(file,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==b"R"));
    session.overwrite_at(alias,0,b"x",123456791,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes:1,..}));
    session.read_at(file,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==b"x"));
    session.close(file).unwrap();session.close(alias).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==alias));
    session.read_at(neighbor,0,65536).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==expected[..8192+77]));
    session.close(neighbor).unwrap();session.close(root).unwrap();assert!(session.release().is_ok());
    let path=save_image(&state.borrow(),"live-truncate");let check=std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();assert!(check.status.success(),"{:?}",check);
}
#[test]
fn live_truncate_restarts_without_losing_confirmed_neighbor_size(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let expected=read_named(fresh_stable(state.borrow().stable.clone()),"/lost+found/nested");
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));session.open_path("/lost+found/nested").unwrap();let SessionEvent::Opened(neighbor,_)=session_event(&mut session)else{panic!("neighbor")};
    session.truncate(neighbor,4096,123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Truncated{..}));
    session.truncate(file,0,123456791,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Truncated{..}));let stable=state.borrow().stable.clone();drop(session);
    assert_eq!(read_named(clear_orphans(fresh_stable(stable)),"/lost+found/nested"),expected[..4096]);
}
#[test]
fn live_truncate_io_failure_never_acknowledges_and_can_recover(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));state.borrow_mut().fail_flush=true;
    session.truncate(file,1,123456790,0).unwrap();let mut failed=false;for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(_)=>{failed=true;break},Ok(Some(_))=>panic!("failed truncate acknowledged")}}assert!(failed);assert!(session.release().is_err());drop(clear_orphans(fresh_stable(state.borrow().stable.clone())));
}

#[test]
fn live_append_allocates_for_orphan_and_neighbor_preserving_aliases(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_inode(12).unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session)else{panic!("alias")};
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
    session.open_path("/lost+found/nested").unwrap();let SessionEvent::Opened(neighbor,_)=session_event(&mut session)else{panic!("neighbor")};
    for id in [file,neighbor] {
        session.truncate(id,137,123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Truncated{..}));
        for input in [&b"tail"[..],&[b'Z';5000][..]] {
            session.append(id,input,123456791,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes,..} if bytes==input.len()));
        }
        session.read_at(id,137,6000).unwrap();let mut expected=b"tail".to_vec();expected.extend_from_slice(&[b'Z';5000]);
        assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==expected));
    }
    assert_eq!(session.len(file),session.len(alias));
    session.truncate(alias,0,123456792,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Truncated{..}));
    session.append(file,b"empty regrowth",123456793,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
    session.read_at(alias,0,100).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==b"empty regrowth"));
    session.close(file).unwrap();session.close(alias).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Closed(f) if f==alias));
    session.close(neighbor).unwrap();session.close(root).unwrap();assert!(session.release().is_ok());
    let path=save_image(&state.borrow(),"live-append");let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
}
#[test]
fn live_append_recovery_preserves_acknowledged_linked_data(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let mut expected=read_named(fresh_stable(state.borrow().stable.clone()),"/lost+found/nested");
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
    session.open_path("/lost+found/nested").unwrap();let SessionEvent::Opened(neighbor,_)=session_event(&mut session)else{panic!("neighbor")};
    for id in [file,neighbor]{session.append(id,&[b'A';5000],123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));}
    session.fdatasync(neighbor).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Synced(_)));
    expected.extend_from_slice(&[b'A';5000]);let stable=state.borrow().stable.clone();drop(session);
    assert_eq!(read_named(clear_orphans(fresh_stable(stable)),"/lost+found/nested"),expected);
}
#[test]
fn live_append_io_failure_never_acknowledges(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for flush in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
        {let mut s=state.borrow_mut();s.fail_flush=flush;s.fail_write=!flush;}
        session.append(file,&[b'Z';5000],123456790,0).unwrap();let mut failed=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(_)=>{failed=true;break},Ok(Some(_))=>panic!("failed append acknowledged")}}
        assert!(failed);assert!(session.release().is_err());drop(clear_orphans(fresh_stable(state.borrow().stable.clone())));
    }
}

#[test]
fn live_append_allocation_failure_preserves_journal_owner(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for mode in [0,3]{
        let (disk,state)=setup();let disk=clean_disk(disk);alter_allocation_bitmap(&state,mode);
        let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
        let stable=state.borrow().stable.clone();let writes=state.borrow().writes;let size=session.len(file).unwrap();
        session.append(file,&[b'A';8192],123456790,0).unwrap();let mut failed=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Ok(Some(_))=>panic!("allocation unexpectedly committed"),Err(e)=>{assert_eq!(e,Error::NoSpace);failed=true;break}}}
        assert!(failed);assert_eq!(state.borrow().stable,stable);assert_eq!(state.borrow().writes,writes);assert_eq!(session.len(file),Ok(size));
        session.overwrite_at(file,0,b"safe",123456791,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
        session.read_at(file,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==b"safe"));
        session.close(file).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Closed(f) if f==file));
        session.close(root).unwrap();assert!(session.release().is_ok());
    }
}
#[test]
fn live_append_power_cuts_preserve_neighbor_transaction_and_reclaim_orphan(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let original=read_named(fresh_stable(state.borrow().stable.clone()),"/lost+found/nested");
    let (session,_file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
    session.open_path("/lost+found/nested").unwrap();let SessionEvent::Opened(neighbor,_)=session_event(&mut session)else{panic!("neighbor")};
    session.append(neighbor,&[b'P';5000],123456790,0).unwrap();
    let mut cuts=Vec::new();let mut finished=false;
    for _ in 0..10000 {
        let done=session.poll().unwrap();let ack=matches!(done,Some(SessionEvent::Written{..}));
        assert!(done.is_none()||ack);let s=state.borrow();cuts.push((s.stable.clone(),ack));
        let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,ack));
        if ack{finished=true;break}
    }
    assert!(finished);let mut expected=original.clone();expected.extend_from_slice(&[b'P';5000]);
    for (stable,ack) in cuts {
        let disk=clear_orphans(fresh_stable(stable));let actual=read_named(disk,"/lost+found/nested");
        assert!(actual==original||actual==expected);if ack{assert_eq!(actual,expected);}
    }
}
#[test]
fn live_namespace_rename_and_link_keep_orphan_handles_and_recoverable_errors(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.open_directory("/lost+found").unwrap();let SessionEvent::Opened(dir,_)=session_event(&mut session)else{panic!("dir")};
    session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
    session.rename_to_noreplace(dir,"nested",root,"root-full",123456790,0).unwrap();
    let mut rejected=false;for _ in 0..1000{match session.poll(){Ok(None)=>{},Err(Error::Exists)=>{rejected=true;break},_=>panic!("unexpected namespace event")}}assert!(rejected);
    session.rename_to_noreplace(dir,"missing",root,"moved",123456790,0).unwrap();
    let mut rejected=false;for _ in 0..1000{match session.poll(){Ok(None)=>{},Err(Error::NotFound)=>{rejected=true;break},_=>panic!("unexpected namespace event")}}assert!(rejected);
    session.rename_to_noreplace(dir,"nested",root,"moved",123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Renamed{..}));
    session.link(root,"moved",dir,"alias",123456791,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Linked{..}));
    session.rename_noreplace(root,"moved","renamed",123456792,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Renamed{..}));
    session.open_path("/lost+found/alias").unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session)else{panic!("alias")};
    session.overwrite_at(alias,0,b"linked",123456793,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
    session.open_path("/renamed").unwrap();let SessionEvent::Opened(renamed,_)=session_event(&mut session)else{panic!("renamed")};
    session.read_at(renamed,0,6).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==b"linked"));
    session.read_at(file,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==b"RRRR"));
    session.close(file).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Closed(f) if f==file));
    for id in [root,dir,alias,renamed]{session.close(id).unwrap();}assert!(session.release().is_ok());
    let path=save_image(&state.borrow(),"live-namespace");let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
}
#[test]
fn live_namespace_power_cuts_preserve_atomic_rename_and_link(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for link in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,_file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        session.open_directory("/lost+found").unwrap();let SessionEvent::Opened(dir,_)=session_event(&mut session)else{panic!("dir")};
        session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
        if link{session.link(dir,"nested",root,"new",123456790,0).unwrap()}else{session.rename_to_noreplace(dir,"nested",root,"new",123456790,0).unwrap()}
        let mut cuts=Vec::new();let mut finished=false;
        for _ in 0..10000{
            let done=session.poll().unwrap();let ack=if link{matches!(done,Some(SessionEvent::Linked{..}))}else{matches!(done,Some(SessionEvent::Renamed{..}))};
            assert!(done.is_none()||ack);let s=state.borrow();cuts.push((s.stable.clone(),ack));
            let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,ack));
            if ack{finished=true;break}
        }
        assert!(finished);
        for (stable,ack) in cuts{
            let disk=clear_orphans(fresh_stable(stable));
            let mut session=ReadSession::from_handle(open_named(disk,"/root-full")).unwrap().0.into_writable().ok().unwrap();
            session.open_path("/new").unwrap();let mut added=false;
            for _ in 0..1000{match session.poll(){Ok(None)=>{},Ok(Some(SessionEvent::Opened(id,_)))=>{added=true;session.close(id).unwrap();break},Err(Error::NotFound)=>break,_=>panic!("unexpected namespace event")}}
            if ack{assert!(added)}
            session.open_path("/lost+found/nested").unwrap();let mut old=false;
            for _ in 0..1000{match session.poll(){Ok(None)=>{},Ok(Some(SessionEvent::Opened(id,_)))=>{old=true;session.close(id).unwrap();break},Err(Error::NotFound)=>break,_=>panic!("unexpected namespace event")}}
            assert_eq!(old,link||!added);
        }
    }
}
#[test]
fn live_namespace_failed_flush_never_acknowledges(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,_file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
    state.borrow_mut().fail_flush=true;session.rename_noreplace(root,"root-full","renamed",123456790,0).unwrap();let mut failed=false;
    for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(_)=>{failed=true;break},Ok(Some(_))=>panic!("failed rename acknowledged")}}
    assert!(failed);assert!(session.release().is_err());drop(clear_orphans(fresh_stable(state.borrow().stable.clone())));
}
#[test]
fn selected_orphan_reclaims_middle_and_tail_without_losing_other_inodes(){
    for order in [[13,12,14],[12,14,13]]{
        let (disk,state)=orphan_disk(BTreeMap::new());let mut owner=dirty_checkpoint(disk);let mut remaining=vec![14,13,12];
        for number in order{
            let before=u32::from_le_bytes(owner.superblock()[16..20].try_into().unwrap());
            let mut op=aluminos_ext4::ReclaimOrphan::selected(owner,number,64,123456789,0).unwrap();let mut committed=None;
            for _ in 0..10000{if let Some(done)=op.poll().unwrap(){committed=Some(done);break}}
            owner=resume_dirty(committed.unwrap());remaining.retain(|&n|n!=number);
            assert_eq!(u32::from_le_bytes(owner.superblock()[16..20].try_into().unwrap()),before+1);
            let (disk,_)=orphan_disk(state.borrow().stable.clone());let mut scan=aluminos_ext4::InspectOrphans::start(disk,64).unwrap();let mut result=None;
            for _ in 0..1000{if let Some(chain)=scan.poll().unwrap(){result=Some(chain);break}}
            assert_eq!(result.unwrap().inodes().iter().map(|i|i.number).collect::<Vec<_>>(),remaining);
        }
        drop(clean_disk(owner.into_device()));
        let source=std::path::PathBuf::from(std::env::var_os("ALUMINOS_EXT4_ORPHAN_IMAGE").unwrap());
        let output=source.with_file_name(format!("selected-orphan-{}-{}.raw",std::process::id(),order[0]));copy_image(&source,&output);
        use std::io::Write;let mut image=std::fs::OpenOptions::new().write(true).open(&output).unwrap();
        for (&sector,bytes) in &state.borrow().stable{image.seek(SeekFrom::Start(sector*512)).unwrap();image.write_all(bytes).unwrap()}image.sync_all().unwrap();drop(image);
        let check=std::process::Command::new("e2fsck").arg("-fn").arg(output).output().unwrap();assert!(check.status.success(),"{:?}",check);
    }
}
#[test]
fn selected_orphan_reclamation_is_atomic_across_power_cuts(){
    for number in [13,12]{
        let (disk,state)=orphan_disk(BTreeMap::new());let owner=dirty_checkpoint(disk);let initial=u32::from_le_bytes(owner.superblock()[16..20].try_into().unwrap());
        let mut op=aluminos_ext4::ReclaimOrphan::selected(owner,number,64,123456789,0).unwrap();let mut cuts=Vec::new();let mut committed=None;
        for _ in 0..10000{let done=op.poll().unwrap();let s=state.borrow();cuts.push((s.stable.clone(),done.is_some()));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,done.is_some()));if done.is_some(){committed=done;break}}
        let mut cp=committed.unwrap().checkpoint().unwrap();let mut durable=None;
        for _ in 0..1000{let done=cp.poll().unwrap();let s=state.borrow();cuts.push((s.stable.clone(),true));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,true));if done.is_some(){durable=done;break}}
        let mut finish=durable.unwrap().keep_dirty().unwrap();let mut finished=false;
        for _ in 0..1000{let done=finish.poll().unwrap();cuts.push((state.borrow().stable.clone(),true));if done.is_some(){finished=true;break}}assert!(finished);
        for (stable,ack) in cuts{
            let (disk,_)=orphan_disk(stable);let owner=dirty_checkpoint(disk);let free=u32::from_le_bytes(owner.superblock()[16..20].try_into().unwrap());
            let mut scan=aluminos_ext4::InspectOrphans::start(owner.into_device(),64).unwrap();let mut result=None;
            for _ in 0..1000{if let Some(chain)=scan.poll().unwrap(){result=Some(chain);break}}
            let result=result.unwrap();let actual=result.inodes().iter().map(|i|i.number).collect::<Vec<_>>();
            let after=vec![14,13,12].into_iter().filter(|&n|n!=number).collect::<Vec<_>>();
            assert!(actual==vec![14,13,12]||actual==after);if ack{assert_eq!(actual,after)}assert_eq!(free,initial+u32::from(actual==after));
        }
    }
}
#[test]
fn selected_missing_orphan_is_rejected_without_writes(){
    let (disk,state)=orphan_disk(BTreeMap::new());let owner=dirty_checkpoint(disk);let writes=state.borrow().writes;
    let mut op=aluminos_ext4::ReclaimOrphan::selected(owner,15,64,123456789,0).unwrap();let mut rejected=false;
    for _ in 0..1000{match op.poll(){Ok(None)=>{},Err(Error::NotFound)=>{rejected=true;break},_=>panic!("unexpected reclamation")}}assert!(rejected);assert_eq!(state.borrow().writes,writes);
}

#[test]
fn multiple_live_orphans_close_in_any_order_and_refresh_remaining_aliases(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for order in [[0,1,2],[0,2,1],[1,0,2],[1,2,0],[2,0,1],[2,1,0]]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,first)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_path("/lost+found/nested").unwrap();let SessionEvent::Opened(second,_)=session_event(&mut session)else{panic!("second")};
        session.open_path("/root-full").unwrap();let SessionEvent::Opened(third,_)=session_event(&mut session)else{panic!("third")};
        session.open_inode(14).unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session)else{panic!("alias")};
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        session.open_directory("/lost+found").unwrap();let SessionEvent::Opened(dir,_)=session_event(&mut session)else{panic!("dir")};
        for (directory,name) in [(root,"extent-probe"),(dir,"nested"),(root,"root-full")]{
            session.unlink(directory,name,123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
        }
        session.link(root,"leaf-full",root,"extra-link",123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Linked{..}));
        session.unlink(root,"extra-link",123456791,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
        let writes=state.borrow().writes;
        session.unlink(root,"leaf-full",1,0).unwrap();let mut rejected=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::Unsupported)=>{rejected=true;break},_=>panic!("invalid deletion time acknowledged")}}
        assert!(rejected);assert_eq!(state.borrow().writes,writes);
        session.unlink(root,"leaf-full",123456792,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
        session.close(third).unwrap(); // last alias still owns the third inode
        let files=[first,second,alias];let mut alive=[true;3];
        for n in order{
            session.close(files[n]).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==files[n]));alive[n]=false;
            for (i,&id) in files.iter().enumerate(){if alive[i]{
                session.overwrite_at(id,0,b"alive",123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
                session.append(id,b"tail",123456791,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
                session.read_at(id,0,5).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==b"alive"));
            }}
        }
        session.close(root).unwrap();session.close(dir).unwrap();assert!(session.release().is_ok());
        let path=save_image(&state.borrow(),&format!("multi-orphan-{}{}{}",order[0],order[1],order[2]));
        let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
    }
}
#[test]
fn multiple_live_orphan_unlink_and_middle_close_survive_power_cuts(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for mode in 0..3{
        let closing=mode==1;
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,first)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_path("/root-full").unwrap();let SessionEvent::Opened(second,_)=session_event(&mut session)else{panic!("second")};
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
        session.unlink(root,"root-full",123456790,0).unwrap();
        if mode!=0{assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));if closing{session.close(first).unwrap()}else{session.unlink(root,"leaf-full",123456791,0).unwrap()}}
        let mut cuts=Vec::new();let mut finished=false;
        for _ in 0..10000{
            let done=session.poll().unwrap();let ack=if closing{matches!(done,Some(SessionEvent::Closed(id)) if id==first)}else{matches!(done,Some(SessionEvent::Unlinked{..}))};
            assert!(done.is_none()||ack);let s=state.borrow();cuts.push((s.stable.clone(),ack));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,ack));
            if ack{finished=true;break}
        }
        assert!(finished);
        for (stable,ack) in cuts{
            let disk=clear_orphans(fresh_stable(stable));let (read,_)=ReadSession::from_handle(open_named(disk,"/lost+found/nested")).unwrap();let mut read=read.into_writable().ok().unwrap();
            read.open_path(if mode==2{"/leaf-full"}else{"/root-full"}).unwrap();let mut exists=false;let mut resolved=false;
            for _ in 0..1000{match read.poll(){Ok(None)=>{},Ok(Some(SessionEvent::Opened(_,_)))=>{exists=true;resolved=true;break},Err(Error::NotFound)=>{resolved=true;break},_=>panic!("unexpected lookup")}}
            assert!(resolved);if ack||closing{assert!(!exists);}
        }
        session.overwrite_at(second,0,b"survived",123456791,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
    }
}
fn create_options()->aluminos_ext4::CreateOptions{
    aluminos_ext4::CreateOptions{mode:0x81a4,uid:65537,gid:70000,generation:123,seconds:123456789,nanoseconds:123456789}
}
#[test]
fn create_file_allocates_initializes_and_links_then_supports_writes_and_reuse(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for orphan in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        if orphan{session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        let mut previous=None;
        for _ in 0..2{
            session.create(root,"new-file",create_options()).unwrap();let SessionEvent::Created{inode,..}=session_event(&mut session)else{panic!("created")};
            if let Some(previous)=previous{assert_eq!(inode,previous)}previous=Some(inode);
            session.open_path("/new-file").unwrap();let SessionEvent::Opened(file,_)=session_event(&mut session)else{panic!("file")};assert_eq!(session.len(file),Ok(0));
            session.append(file,b"created data",123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
            session.read_at(file,0,100).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(bytes) if bytes==b"created data"));
            session.close(file).unwrap();session.unlink(root,"new-file",123456791,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
        }
        session.create(root,"kept",create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        let writes=state.borrow().writes;session.create(root,"kept",create_options()).unwrap();let mut rejected=false;
        for _ in 0..1000{match session.poll(){Ok(None)=>{},Err(Error::Exists)=>{rejected=true;break},_=>panic!("duplicate create accepted")}}assert!(rejected);assert_eq!(state.borrow().writes,writes);
        session.close(old).unwrap();if orphan{assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==old));}
        session.close(root).unwrap();assert!(session.release().is_ok());
        let path=save_image(&state.borrow(),&format!("created-{orphan}"));let check=std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();assert!(check.status.success(),"{:?}",check);
        let stat=std::process::Command::new("debugfs").args(["-R","stat /kept"]).arg(path).output().unwrap();let text=String::from_utf8_lossy(&stat.stdout);assert!(text.contains("65537")&&text.contains("70000")&&text.contains("Size: 0"),"{text}");
    }
}
#[test]
fn create_file_power_cuts_never_publish_unallocated_or_uninitialized_inodes(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for orphan in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,_old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        if orphan{session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        session.create(root,"atomic",create_options()).unwrap();let mut cuts=Vec::new();let mut finished=false;
        for _ in 0..10000{
            let done=session.poll().unwrap();let ack=matches!(done,Some(SessionEvent::Created{..}));assert!(done.is_none()||ack);
            let s=state.borrow();cuts.push((s.stable.clone(),ack));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,ack));
            if ack{finished=true;break}
        }
        assert!(finished);
        for (stable,ack) in cuts{
            let (disk,reboot)=setup();reboot.borrow_mut().stable=stable;
            let dirty=reboot.borrow().stable[&2][96]&4!=0;let disk=if orphan{clear_orphans(disk)}else if dirty{clean_disk(disk)}else{disk};
            let (read,old)=ReadSession::from_handle(open_named(disk,"/lost+found/nested")).unwrap();let mut read=read.into_writable().ok().unwrap();read.open_path("/atomic").unwrap();
            let mut exists=false;let mut resolved=false;
            for _ in 0..1000{match read.poll(){Ok(None)=>{},Ok(Some(SessionEvent::Opened(id,_)))=>{assert_eq!(read.len(id),Ok(0));read.close(id).unwrap();exists=true;resolved=true;break},Err(Error::NotFound)=>{resolved=true;break},_=>panic!("invalid created inode")}}
            assert!(resolved);if ack{assert!(exists)}
            read.close(old).unwrap();assert!(read.release().is_ok());
            // Strict Linux checking covers bitmap, directory and inode agreement.
            if ack{let path=save_image(&reboot.borrow(),&format!("create-cut-{orphan}"));let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);}
        }
    }
}
#[test]
fn create_file_write_or_flush_failure_never_acknowledges(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for (flush,directory) in [(false,false),(true,false),(false,true),(true,true)]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,_)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        {let mut s=state.borrow_mut();s.fail_write=!flush;s.fail_flush=flush;}
        let mut options=create_options();if directory{options.mode=0x41ed;}session.create(root,"failed",options).unwrap();let mut failed=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(_)=>{failed=true;break},Ok(Some(_))=>panic!("failed create acknowledged")}}assert!(failed);assert!(session.release().is_err());
        let stable=state.borrow().stable.clone();let dirty=stable[&2][96]&4!=0;let disk=fresh_stable(stable);drop(if dirty{clean_disk(disk)}else{disk});
    }
}

#[test]
fn mkdir_allocates_directory_and_supports_nested_creation_with_live_orphans(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for orphan in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        if orphan{session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        let mut options=create_options();options.mode=0x41ed;
        session.create(root,"new-dir",options).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        session.open_directory("/new-dir").unwrap();let SessionEvent::Opened(dir,_)=session_event(&mut session)else{panic!("dir")};
        assert_eq!(session.len(dir),Ok(4096));
        session.create(dir,"nested",options).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        session.open_directory("/new-dir/nested").unwrap();let SessionEvent::Opened(nested,_)=session_event(&mut session)else{panic!("nested")};
        session.create(nested,"data",create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        session.open_path("/new-dir/nested/data").unwrap();let SessionEvent::Opened(file,_)=session_event(&mut session)else{panic!("file")};
        session.append(file,b"new directory payload",123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
        session.close(file).unwrap();session.close(nested).unwrap();session.close(dir).unwrap();session.close(root).unwrap();
        session.close(old).unwrap();if orphan{assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==old));}assert!(session.release().is_ok());
        let path=save_image(&state.borrow(),&format!("mkdir-{orphan}"));
        let check=std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();assert!(check.status.success(),"{:?}",check);
        let read=std::process::Command::new("debugfs").args(["-R","cat /new-dir/nested/data"]).arg(&path).output().unwrap();assert_eq!(read.stdout,b"new directory payload");
        let stat=std::process::Command::new("debugfs").args(["-R","stat /new-dir"]).arg(path).output().unwrap();let text=String::from_utf8_lossy(&stat.stdout);assert!(text.contains("65537")&&text.contains("70000")&&text.contains("Links: 3"),"{text}");
    }
}
#[test]
fn mkdir_power_cuts_preserve_allocation_dot_entries_and_parent_links(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for orphan in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,_)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        if orphan{session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        let mut options=create_options();options.mode=0x41ed;session.create(root,"atomic-dir",options).unwrap();let mut cuts=Vec::new();let mut finished=false;
        for _ in 0..10000{
            let done=session.poll().unwrap();let ack=matches!(done,Some(SessionEvent::Created{..}));assert!(done.is_none()||ack);
            let s=state.borrow();cuts.push((s.stable.clone(),ack));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,ack));
            if ack{finished=true;break}
        }
        assert!(finished);
        cuts.dedup();
        for (index,(stable,ack)) in cuts.into_iter().enumerate(){
            let (disk,reboot)=setup();reboot.borrow_mut().stable=stable;let dirty=reboot.borrow().stable[&2][96]&4!=0;
            let disk=if orphan{clear_orphans(disk)}else if dirty{clean_disk(disk)}else{disk};
            let (read,old)=ReadSession::from_handle(open_named(disk,"/lost+found/nested")).unwrap();let mut read=read.into_writable().ok().unwrap();read.open_directory("/atomic-dir").unwrap();
            let mut exists=false;let mut resolved=false;
            for _ in 0..1000{match read.poll(){Ok(None)=>{},Ok(Some(SessionEvent::Opened(id,_)))=>{assert_eq!(read.len(id),Ok(4096));read.close(id).unwrap();exists=true;resolved=true;break},Err(Error::NotFound)=>{resolved=true;break},_=>panic!("invalid new directory")}}
            assert!(resolved);if ack{assert!(exists)}read.close(old).unwrap();assert!(read.release().is_ok());
            let path=save_image(&reboot.borrow(),&format!("mkdir-cut-{orphan}-{index}"));let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
        }
    }
}

#[test]
fn mkdir_allocation_and_parent_link_limits_leave_no_partial_inode(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for orphan in [false,true]{for links in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);
        if links{patch_named_inode(&state,"/",2,|raw|raw[26..28].copy_from_slice(&65000u16.to_le_bytes()));}else{alter_allocation_bitmap(&state,0);}
        let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        if orphan{session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        let stable=state.borrow().stable.clone();let writes=state.borrow().writes;
        let mut options=create_options();options.mode=0x41ed;session.create(root,"rejected-dir",options).unwrap();let mut rejected=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(error)=>{assert_eq!(error,if links{Error::TooManyLinks}else{Error::NoSpace});rejected=true;break},_=>panic!("invalid mkdir accepted")}}
        assert!(rejected);assert_eq!(state.borrow().stable,stable);assert_eq!(state.borrow().writes,writes);
        session.overwrite_at(file,0,b"safe",123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
        session.read_at(file,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==b"safe"));
        session.close(file).unwrap();if orphan{assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==file));}
        session.close(root).unwrap();assert!(session.release().is_ok());
    }}
}

fn long_directory_name(index:usize)->String{format!("{index:04}-{}","x".repeat(250))}
#[test]
fn directory_growth_preserves_entries_and_expands_extent_root(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    let mut options=create_options();options.mode=0x41ed;
    session.create(root,"growing",options).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
    session.open_directory("/growing").unwrap();let SessionEvent::Opened(dir,_)=session_event(&mut session)else{panic!("dir")};
    session.open_directory("/growing").unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session)else{panic!("alias")};
    for index in 0..110{
        let mut o=create_options();if index%2==0{o.mode=0x41ed;}
        session.create(dir,&long_directory_name(index),o).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        assert_eq!(session.len(dir),session.len(alias));
    }
    assert!(session.len(dir).unwrap()>=7*4096);
    for index in 0..110{
        let path=format!("/growing/{}",long_directory_name(index));
        if index%2==0{session.open_directory(&path).unwrap()}else{session.open_path(&path).unwrap()}
        let SessionEvent::Opened(id,_)=session_event(&mut session)else{panic!("entry")};assert_eq!(session.len(id),Ok(if index%2==0{4096}else{0}));session.close(id).unwrap();
    }
    for id in [alias,dir,root,old]{session.close(id).unwrap();}assert!(session.release().is_ok());
    let path=save_image(&state.borrow(),"directory-growth");let check=std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();assert!(check.status.success(),"{:?}",check);
    let stat=std::process::Command::new("debugfs").args(["-R","stat /growing"]).arg(path).output().unwrap();let text=String::from_utf8_lossy(&stat.stdout);assert!(text.contains("(ETB0)"),"extent root did not expand: {text}");
}
#[test]
fn directory_growth_and_extent_root_conversion_are_atomic_across_power_cuts(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for orphan in [false,true]{for count in [15,60]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,_old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        let mut options=create_options();options.mode=0x41ed;
        session.create(root,"full",options).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        session.open_directory("/full").unwrap();let SessionEvent::Opened(dir,_)=session_event(&mut session)else{panic!("dir")};
        // Child blocks prevent adjacent parent extents from merging, so the
        // fifth leaf forces the actual inline-to-external extent transition.
        for index in 0..count{session.create(dir,&long_directory_name(index),options).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));}
        let before=session.len(dir).unwrap();assert_eq!(before,(count/15) as u64*4096);
        if orphan{session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        let name=long_directory_name(count);if count==15{options.mode=0x81a4;}
        session.create(dir,&name,options).unwrap();let mut cuts=Vec::new();let mut finished=false;
        for _ in 0..10000{
            let done=session.poll().unwrap();let ack=matches!(done,Some(SessionEvent::Created{..}));assert!(done.is_none()||ack);
            let s=state.borrow();cuts.push((s.stable.clone(),ack));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,ack));
            if ack{finished=true;break}
        }
        assert!(finished);assert_eq!(session.len(dir),Ok(before+4096));cuts.dedup();
        for (index,(stable,ack)) in cuts.into_iter().enumerate(){
            let (disk,reboot)=setup();reboot.borrow_mut().stable=stable;let dirty=reboot.borrow().stable[&2][96]&4!=0;
            let disk=if orphan{clear_orphans(disk)}else if dirty{clean_disk(disk)}else{disk};
            let (read,old)=ReadSession::from_handle(open_named(disk,"/lost+found/nested")).unwrap();let mut read=read.into_writable().ok().unwrap();
            let path=format!("/full/{name}");if count==15{read.open_path(&path).unwrap()}else{read.open_directory(&path).unwrap()}
            let mut exists=false;let mut resolved=false;
            for _ in 0..1000{match read.poll(){Ok(None)=>{},Ok(Some(SessionEvent::Opened(id,_)))=>{assert_eq!(read.len(id),Ok(if count==15{0}else{4096}));read.close(id).unwrap();exists=true;resolved=true;break},Err(Error::NotFound)=>{resolved=true;break},_=>panic!("invalid directory extension")}}
            assert!(resolved);if ack{assert!(exists)}read.open_directory("/full").unwrap();let SessionEvent::Opened(parent,_)=session_event(&mut read)else{panic!("parent")};assert_eq!(read.len(parent),Ok(before+if exists{4096}else{0}));read.close(parent).unwrap();read.close(old).unwrap();assert!(read.release().is_ok());
            let path=save_image(&reboot.borrow(),&format!("directory-growth-cut-{orphan}-{count}-{index}"));let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
        }
    }}
}

#[test]
fn directory_growth_allocation_failure_discards_all_private_allocations(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    let mut options=create_options();options.mode=0x41ed;session.create(root,"full",options).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
    session.open_directory("/full").unwrap();let SessionEvent::Opened(dir,_)=session_event(&mut session)else{panic!("dir")};
    for index in 0..15{session.create(dir,&long_directory_name(index),create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));}
    for id in [dir,root,old]{session.close(id).unwrap();}let disk=session.release().ok().unwrap();
    // One block can initialize the child, but cannot also grow its parent.
    alter_allocation_bitmap(&state,3);
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/full").unwrap();let SessionEvent::Opened(dir,_)=session_event(&mut session)else{panic!("dir")};
    let stable=state.borrow().stable.clone();let writes=state.borrow().writes;
    session.create(dir,&long_directory_name(15),options).unwrap();let mut rejected=false;
    for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::NoSpace)=>{rejected=true;break},_=>panic!("partial growth accepted")}}
    assert!(rejected);assert_eq!(state.borrow().stable,stable);assert_eq!(state.borrow().writes,writes);assert_eq!(session.len(dir),Ok(4096));
    session.overwrite_at(file,0,b"safe",123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
    session.close(file).unwrap();session.close(dir).unwrap();assert!(session.release().is_ok());
}

#[test]
fn symlink_creation_and_readlink_interoperate_for_inline_and_block_targets(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for orphan in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        if orphan{session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        for length in [1,59,60,255,4095]{
            let name=format!("link-{length}");let target=vec![b'x';length];session.symlink(root,&name,&target,create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
            session.readlink(root,&name).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::ReadLink(bytes) if bytes==target));
        }
        let writes=state.borrow().writes;
        for target in [&b""[..],&b"a\0b"[..],&vec![b'x';4096][..]]{assert_eq!(session.symlink(root,"bad",target,create_options()),Err(Error::Unsupported));}
        assert_eq!(state.borrow().writes,writes);
        session.readlink(root,"lost+found").unwrap();let mut rejected=false;for _ in 0..1000{match session.poll(){Ok(None)=>{},Err(Error::NotSymlink)=>{rejected=true;break},_=>panic!("readlink accepted directory")}}assert!(rejected);
        session.readlink(root,"missing").unwrap();let mut rejected=false;for _ in 0..1000{match session.poll(){Ok(None)=>{},Err(Error::NotFound)=>{rejected=true;break},_=>panic!("missing link")}}assert!(rejected);
        session.close(old).unwrap();if orphan{assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==old));}session.close(root).unwrap();assert!(session.release().is_ok());
        let path=save_image(&state.borrow(),&format!("symlink-{orphan}"));let check=std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();assert!(check.status.success(),"{:?}",check);
        for length in [1,59,60,255,4095]{let stat=std::process::Command::new("debugfs").args(["-R",&format!("stat /link-{length}")]).arg(&path).output().unwrap();let text=String::from_utf8_lossy(&stat.stdout);assert!(text.contains("Type: symlink")&&text.contains(&format!("Size: {length}")),"{text}");}
    }
}
#[test]
fn symlink_targets_survive_power_loss_atomically_with_namespace(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for orphan in [false,true]{for length in [59,60]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,_old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        if orphan{session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        let target=vec![b'y';length];session.symlink(root,"atomic-link",&target,create_options()).unwrap();let mut cuts=Vec::new();let mut finished=false;
        for _ in 0..10000{let done=session.poll().unwrap();let ack=matches!(done,Some(SessionEvent::Created{..}));assert!(done.is_none()||ack);let s=state.borrow();cuts.push((s.stable.clone(),ack));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,ack));if ack{finished=true;break}}
        assert!(finished);cuts.dedup();
        for (index,(stable,ack)) in cuts.into_iter().enumerate(){
            let (disk,reboot)=setup();reboot.borrow_mut().stable=stable;let dirty=reboot.borrow().stable[&2][96]&4!=0;let disk=if orphan{clear_orphans(disk)}else if dirty{clean_disk(disk)}else{disk};
            let (read,old)=ReadSession::from_handle(open_named(disk,"/lost+found/nested")).unwrap();let mut read=read.into_writable().ok().unwrap();read.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut read)else{panic!("root")};read.readlink(root,"atomic-link").unwrap();
            let mut exists=false;let mut resolved=false;for _ in 0..1000{match read.poll(){Ok(None)=>{},Ok(Some(SessionEvent::ReadLink(bytes)))=>{assert_eq!(bytes,target);exists=true;resolved=true;break},Err(Error::NotFound)=>{resolved=true;break},_=>panic!("invalid symlink")}}
            assert!(resolved);if ack{assert!(exists)}read.close(root).unwrap();read.close(old).unwrap();assert!(read.release().is_ok());
            let path=save_image(&reboot.borrow(),&format!("symlink-cut-{orphan}-{length}-{index}"));let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
        }
    }}
}
#[test]
fn symlink_failed_write_or_flush_never_acknowledges(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for flush in [false,true]{for length in [59,60]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,_)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        {let mut s=state.borrow_mut();s.fail_write=!flush;s.fail_flush=flush;}
        session.symlink(root,"failed",&vec![b'z';length],create_options()).unwrap();let mut failed=false;for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(_)=>{failed=true;break},Ok(Some(_))=>panic!("failed symlink acknowledged")}}assert!(failed);assert!(session.release().is_err());
    }}
}

#[test]
fn session_resolves_absolute_relative_and_intermediate_symlinks_without_writes(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for orphan in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let expected=read_named(fresh_stable(state.borrow().stable.clone()),"/lost+found/nested");let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        session.open_directory("/lost+found").unwrap();let SessionEvent::Opened(folder,_)=session_event(&mut session)else{panic!("folder")};
        let cases:[(&str,&[u8]);7]=[("absolute",b"/lost+found/nested"),("relative",b"lost+found/nested"),("directory",b"lost+found"),("dot",b"./lost+found/./nested"),("up",b"directory/../lost+found/nested"),("root",b"/"),("chain",b"absolute")];
        for (name,target) in cases{session.symlink(root,name,target,create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));}
        for (name,target) in [("parent",&b"../relative"[..]),("through",&b"../directory/nested"[..]),("bound",&b"../../../lost+found/nested"[..])]{session.symlink(folder,name,target,create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));}
        let long=format!("{}lost+found/nested","./".repeat(80));session.symlink(root,"long",long.as_bytes(),create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        if orphan{session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        let writes=state.borrow().writes;
        for path in ["/absolute","/relative","/directory/nested","/dot","/up","/chain","/lost+found/parent","/lost+found/through","/lost+found/bound","/long","/root/lost+found/nested"]{
            session.open_path(path).unwrap();let SessionEvent::Opened(id,_)=session_event(&mut session)else{panic!("resolved")};session.read_at(id,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==expected[..4]),"{path}");session.close(id).unwrap();
        }
        for path in ["/directory","/root"]{session.open_directory(path).unwrap();let SessionEvent::Opened(id,_)=session_event(&mut session)else{panic!("directory link")};session.close(id).unwrap();}
        assert_eq!(state.borrow().writes,writes);
        session.close(folder).unwrap();session.close(root).unwrap();session.close(old).unwrap();if orphan{assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==old));}assert!(session.release().is_ok());
        for path in ["/absolute","/directory/nested","/long"]{assert_eq!(read_named(fresh_stable(state.borrow().stable.clone()),path),expected);}
    }
}
#[test]
fn symlink_resolution_limits_and_wrong_components_preserve_session(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    for (name,target) in [("self",&b"self"[..]),("a",&b"b"[..]),("b",&b"a"[..]),("dangling",&b"missing/../extent-probe"[..]),("notdir",&b"extent-probe/../lost+found/nested"[..]),("trailing",&b"extent-probe/"[..])]{session.symlink(root,name,target,create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));}
    for index in (0..41).rev(){let target=if index==40{"extent-probe".into()}else{format!("hop{}",index+1)};session.symlink(root,&format!("hop{index}"),target.as_bytes(),create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));}
    session.open_path("/hop1").unwrap();let SessionEvent::Opened(id,_)=session_event(&mut session)else{panic!("40 links")};session.close(id).unwrap();
    let writes=state.borrow().writes;
    for (path,expected) in [("/self",Error::SymlinkLoop),("/a",Error::SymlinkLoop),("/hop0",Error::SymlinkLoop),("/dangling",Error::NotFound),("/notdir",Error::NotDirectory),("/trailing",Error::NotDirectory)]{
        session.open_path(path).unwrap();let mut failed=false;for _ in 0..20000{match session.poll(){Ok(None)=>{},Err(e)=>{assert_eq!(e,expected,"{path}");failed=true;break},_=>panic!("invalid path opened")}}assert!(failed);
        session.read_at(old,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==b"RRRR"));
    }
    assert_eq!(state.borrow().writes,writes);session.close(root).unwrap();session.close(old).unwrap();assert!(session.release().is_ok());
}

#[test]
fn symlink_rename_hardlink_and_last_unlink_preserve_target_and_release_storage(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for orphan in [false,true]{for long in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let expected=read_named(fresh_stable(state.borrow().stable.clone()),"/lost+found/nested");let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        session.open_directory("/lost+found").unwrap();let SessionEvent::Opened(dir,_)=session_event(&mut session)else{panic!("dir")};
        if orphan{session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        let target=if long{format!("/{}lost+found/nested","./".repeat(40))}else{"/lost+found/nested".into()};
        let before=state.borrow().stable[&2].clone();let mut reused=None;
        for _ in 0..2{
            session.symlink(root,"source",target.as_bytes(),create_options()).unwrap();let SessionEvent::Created{inode,..}=session_event(&mut session)else{panic!("created")};if let Some(old)=reused{assert_eq!(inode,old)}reused=Some(inode);
            session.link(root,"source",dir,"alias",123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Linked{..}));
            session.rename_to_noreplace(root,"source",dir,"moved",123456791,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Renamed{..}));
            session.readlink(dir,"moved").unwrap();assert!(matches!(session_event(&mut session),SessionEvent::ReadLink(bytes) if bytes==target.as_bytes()));
            session.unlink(dir,"moved",123456792,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
            session.readlink(dir,"alias").unwrap();assert!(matches!(session_event(&mut session),SessionEvent::ReadLink(bytes) if bytes==target.as_bytes()));
            session.open_path("/lost+found/alias").unwrap();let SessionEvent::Opened(file,_)=session_event(&mut session)else{panic!("target")};
            session.unlink(dir,"alias",123456793,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
            session.read_at(file,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(bytes) if bytes==expected[..4]));session.close(file).unwrap();
        }
        let after=state.borrow().stable[&2].clone();assert_eq!(&after[12..20],&before[12..20],"free block/inode counters did not recover");
        session.close(old).unwrap();if orphan{assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==old));}session.close(dir).unwrap();session.close(root).unwrap();assert!(session.release().is_ok());
        assert_eq!(read_named(fresh_stable(state.borrow().stable.clone()),"/lost+found/nested"),expected);
        let path=save_image(&state.borrow(),&format!("symlink-lifecycle-{orphan}-{long}"));let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
    }}
}
#[test]
fn symlink_last_unlink_is_atomic_across_power_cuts(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for orphan in [false,true]{for length in [59,60]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,_old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        let target=vec![b'x';length];session.symlink(root,"victim",&target,create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        if orphan{session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        session.unlink(root,"victim",123456790,0).unwrap();let mut cuts=Vec::new();let mut finished=false;
        for _ in 0..10000{let done=session.poll().unwrap();let ack=matches!(done,Some(SessionEvent::Unlinked{..}));assert!(done.is_none()||ack);let s=state.borrow();cuts.push((s.stable.clone(),ack));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,ack));if ack{finished=true;break}}
        assert!(finished);cuts.dedup();
        for (index,(stable,ack)) in cuts.into_iter().enumerate(){
            let (disk,reboot)=setup();reboot.borrow_mut().stable=stable;let dirty=reboot.borrow().stable[&2][96]&4!=0;let disk=if orphan{clear_orphans(disk)}else if dirty{clean_disk(disk)}else{disk};
            let (read,old)=ReadSession::from_handle(open_named(disk,"/lost+found/nested")).unwrap();let mut read=read.into_writable().ok().unwrap();read.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut read)else{panic!("root")};read.readlink(root,"victim").unwrap();let mut exists=false;let mut resolved=false;
            for _ in 0..1000{match read.poll(){Ok(None)=>{},Ok(Some(SessionEvent::ReadLink(bytes)))=>{assert_eq!(bytes,target);exists=true;resolved=true;break},Err(Error::NotFound)=>{resolved=true;break},_=>panic!("partial symlink unlink")}}assert!(resolved);if ack{assert!(!exists)}read.close(root).unwrap();read.close(old).unwrap();assert!(read.release().is_ok());
            let path=save_image(&reboot.borrow(),&format!("symlink-unlink-cut-{orphan}-{length}-{index}"));let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
        }
    }}
}

#[test]
fn rmdir_rejects_nonempty_and_reclaims_grown_empty_directories(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for orphan in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        if orphan{session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        let before=state.borrow().stable[&2].clone();let mut options=create_options();options.mode=0x41ed;session.create(root,"remove-dir",options).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        session.open_directory("/remove-dir").unwrap();let SessionEvent::Opened(dir,_)=session_event(&mut session)else{panic!("dir")};
        for i in 0..32{session.create(dir,&long_directory_name(i),create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));}
        assert!(session.len(dir).unwrap()>4096);session.close(dir).unwrap();let stable=state.borrow().stable.clone();let writes=state.borrow().writes;
        session.rmdir(root,"remove-dir",123456790,0).unwrap();let mut rejected=false;for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::NotEmpty)=>{rejected=true;break},_=>panic!("nonempty rmdir")}}assert!(rejected);assert_eq!(state.borrow().stable,stable);assert_eq!(state.borrow().writes,writes);
        session.open_directory("/remove-dir").unwrap();let SessionEvent::Opened(dir,_)=session_event(&mut session)else{panic!("dir")};
        for i in 0..32{session.unlink(dir,&long_directory_name(i),123456791,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        session.close(dir).unwrap();session.rmdir(root,"remove-dir",123456792,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
        assert_eq!(&state.borrow().stable[&2][12..20],&before[12..20]);session.close(root).unwrap();session.close(old).unwrap();if orphan{assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==old));}assert!(session.release().is_ok());
        let path=save_image(&state.borrow(),&format!("rmdir-grown-{orphan}"));let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
    }
}
#[test]
fn rmdir_power_cuts_keep_name_inode_and_directory_counters_atomic(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for orphan in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,_old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};let mut options=create_options();options.mode=0x41ed;session.create(root,"victim-dir",options).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        if orphan{session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        session.rmdir(root,"victim-dir",123456790,0).unwrap();let mut cuts=Vec::new();let mut finished=false;
        for _ in 0..10000{let done=session.poll().unwrap();let ack=matches!(done,Some(SessionEvent::Unlinked{..}));assert!(done.is_none()||ack);let s=state.borrow();cuts.push((s.stable.clone(),ack));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,ack));if ack{finished=true;break}}assert!(finished);cuts.dedup();
        for (index,(stable,ack)) in cuts.into_iter().enumerate(){
            let (disk,reboot)=setup();reboot.borrow_mut().stable=stable;let dirty=reboot.borrow().stable[&2][96]&4!=0;let disk=if orphan{clear_orphans(disk)}else if dirty{clean_disk(disk)}else{disk};
            let (read,old)=ReadSession::from_handle(open_named(disk,"/lost+found/nested")).unwrap();let mut read=read.into_writable().ok().unwrap();read.open_directory("/victim-dir").unwrap();let mut exists=false;let mut resolved=false;
            for _ in 0..1000{match read.poll(){Ok(None)=>{},Ok(Some(SessionEvent::Opened(id,_)))=>{assert_eq!(read.len(id),Ok(4096));read.close(id).unwrap();exists=true;resolved=true;break},Err(Error::NotFound)=>{resolved=true;break},_=>panic!("partial rmdir")}}assert!(resolved);if ack{assert!(!exists)}read.close(old).unwrap();assert!(read.release().is_ok());
            let path=save_image(&reboot.borrow(),&format!("rmdir-cut-{orphan}-{index}"));let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
        }
    }
}

#[test]
fn directory_moves_update_parents_preserve_handles_and_reject_cycles(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for orphan in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let expected=read_named(fresh_stable(state.borrow().stable.clone()),"/lost+found/nested");
        let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        session.open_directory("/lost+found").unwrap();let SessionEvent::Opened(moving,_)=session_event(&mut session)else{panic!("moving")};
        let mut options=create_options();options.mode=0x41ed;session.create(root,"destination",options).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        session.open_directory("/destination").unwrap();let SessionEvent::Opened(dest,_)=session_event(&mut session)else{panic!("dest")};
        if orphan{session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        session.relative_metadata(moving,"..",true).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Metadata(stat) if stat.inode==2));
        lookup_stat(&mut session,"/lost+found/nested").unwrap();
        session.rename_to_noreplace(root,"lost+found",dest,"moved",123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Renamed{..}));
        session.symlink(moving,"up",b"../moved/nested",create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        session.open_path("/destination/moved/up").unwrap();let SessionEvent::Opened(file,_)=session_event(&mut session)else{panic!("file")};session.read_at(file,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(bytes) if bytes==expected[..4]));session.close(file).unwrap();
        // A retained capability follows the moved inode, not its former path.
        for path in ["nested","./nested","../moved/nested","../../destination/moved/nested","up"] {
            session.open_relative(moving,path,false).unwrap();
            let SessionEvent::Opened(file,_)=session_event(&mut session)else{panic!("relative open")};
            session.read_at(file,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(bytes) if bytes==expected[..4]));
            session.close(file).unwrap();
        }
        session.relative_metadata(moving,"up",false).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Metadata(stat) if stat.mode&0xf000==0xa000));
        session.relative_metadata(moving,"../moved/up",true).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Metadata(stat) if stat.mode&0xf000==0x8000));
        for path in [".","..","../.."] {
            session.open_relative(moving,path,true).unwrap();let SessionEvent::Opened(file,_)=session_event(&mut session)else{panic!("relative directory")};
            let expected_id=match path{"."=>moving,".."=>dest,_=>root};
            assert_eq!(session.metadata(file).unwrap().inode,session.metadata(expected_id).unwrap().inode);
            session.close(file).unwrap();
        }
        assert_eq!(session.open_relative(old,"nested",false),Err(Error::NotDirectory));
        assert_eq!(session.open_relative(moving,"/destination",true),Err(Error::Unsupported));
        for destination in [dest,moving]{
            let stable=state.borrow().stable.clone();let writes=state.borrow().writes;
            session.rename_to_noreplace(root,"destination",destination,"cycle",123456791,0).unwrap();let mut rejected=false;
            for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::Unsupported)=>{rejected=true;break},Err(e)=>panic!("unexpected cycle error: {e:?}"),Ok(Some(_))=>panic!("cycle accepted")}}assert!(rejected);assert_eq!(state.borrow().stable,stable);assert_eq!(state.borrow().writes,writes);
        }
        session.rename_noreplace(dest,"moved","renamed",123456792,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Renamed{..}));
        session.rename_to_noreplace(dest,"renamed",root,"restored",123456793,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Renamed{..}));
        session.unlink(moving,"up",123456794,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
        session.close(moving).unwrap();session.close(dest).unwrap();session.rmdir(root,"destination",123456795,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
        session.close(root).unwrap();session.close(old).unwrap();if orphan{assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==old));}assert!(session.release().is_ok());
        assert_eq!(read_named(fresh_stable(state.borrow().stable.clone()),"/restored/nested"),expected);
        let path=save_image(&state.borrow(),&format!("directory-move-{orphan}"));let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
    }
}
#[test]
fn directory_move_power_cuts_preserve_name_dotdot_links_and_contents(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for orphan in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let expected=read_named(fresh_stable(state.borrow().stable.clone()),"/lost+found/nested");let (session,_old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        let mut options=create_options();options.mode=0x41ed;session.create(root,"destination",options).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));session.open_directory("/destination").unwrap();let SessionEvent::Opened(dest,_)=session_event(&mut session)else{panic!("dest")};
        if orphan{session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        session.relative_metadata(root,"lost+found/..",true).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Metadata(stat) if stat.inode==2));
        lookup_stat(&mut session,"/lost+found/nested").unwrap();
        session.rename_to_noreplace(root,"lost+found",dest,"moved",123456790,0).unwrap();let mut cuts=Vec::new();let mut finished=false;
        for _ in 0..10000{let done=session.poll().unwrap();let ack=matches!(done,Some(SessionEvent::Renamed{..}));assert!(done.is_none()||ack);let s=state.borrow();cuts.push((s.stable.clone(),ack));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,ack));if ack{finished=true;break}}assert!(finished);cuts.dedup();
        for (index,(stable,ack)) in cuts.into_iter().enumerate(){
            let (disk,reboot)=setup();reboot.borrow_mut().stable=stable;let dirty=reboot.borrow().stable[&2][96]&4!=0;let disk=if orphan{clear_orphans(disk)}else if dirty{clean_disk(disk)}else{disk};drop(disk);
            let mut found=Vec::new();for path in ["/lost+found/nested","/destination/moved/nested"]{
                let mut op=aluminos_ext4::OpenPath::start(fresh_stable(reboot.borrow().stable.clone()),path).unwrap();
                for _ in 0..10000{match op.poll(){Ok(None)=>{},Ok(Some(handle))=>{assert_eq!(handle.len(),expected.len() as u64);found.push(path);break},Err(Error::NotFound)=>break,_=>panic!("partial directory move")}}
            }
            assert_eq!(found.len(),1);if ack{assert_eq!(found[0],"/destination/moved/nested")};assert_eq!(read_named(fresh_stable(reboot.borrow().stable.clone()),found[0]),expected);
            let path=save_image(&reboot.borrow(),&format!("directory-move-cut-{orphan}-{index}"));let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
        }
    }
}

#[test]
fn directory_pages_are_bounded_and_cursors_follow_descriptor_and_mutation_lifetime(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for orphan in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        if orphan{session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        let mut options=create_options();options.mode=0x41ed;session.create(root,"enumerated",options).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        session.open_directory("/enumerated").unwrap();let SessionEvent::Opened(dir,_)=session_event(&mut session)else{panic!("dir")};
        let mut expected=vec![b".".to_vec(),b"..".to_vec()];
        for i in 0..70{let name=if i<50{format!("file-{i}")}else{long_directory_name(i)};session.create(dir,&name,create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));expected.push(name.into_bytes());}
        session.symlink(dir,"link",b"file-1",create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));expected.push(b"link".to_vec());
        session.read_directory(dir,None).unwrap();assert_eq!(session.close(dir),Err(Error::State));let SessionEvent::Directory{entries,next:Some(cursor),file}=session_event(&mut session)else{panic!("first page")};assert_eq!(file,dir);assert_eq!(entries.len(),32);
        assert_eq!(session.read_directory(root,Some(cursor)),Err(Error::State));
        let polls=state.borrow().polls;session.read_directory(dir,Some(cursor)).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Directory{..}));assert_eq!(state.borrow().polls,polls,"same-leaf continuation submitted redundant I/O");

        session.create(dir,"after-cursor",create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));expected.push(b"after-cursor".to_vec());assert_eq!(session.read_directory(dir,Some(cursor)),Err(Error::State));
        session.unlink(dir,"file-3",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));expected.retain(|n|n!=b"file-3");
        let writes=state.borrow().writes;let mut cursor=None;let mut found=Vec::new();let mut done=false;let mut pages=0;
        for _ in 0..20{session.read_directory(dir,cursor).unwrap();let SessionEvent::Directory{entries,next,file}=session_event(&mut session)else{panic!("directory page")};assert_eq!(file,dir);assert!(entries.len()<=32);for entry in entries{assert_eq!(entry.file_type,if entry.name==b"link"{7}else if entry.name==b"."||entry.name==b".."{2}else{1});found.push(entry.name);}pages+=1;cursor=next;if next.is_none(){done=true;break}}
        assert!(done&&pages>=3);found.sort();expected.sort();assert_eq!(found,expected);assert_eq!(state.borrow().writes,writes);
        assert_eq!(session.read_directory(old,None),Err(Error::Unsupported));session.close(dir).unwrap();assert_eq!(session.read_directory(dir,None),Err(Error::State));
        session.close(root).unwrap();session.close(old).unwrap();if orphan{assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==old));}assert!(session.release().is_ok());
    }
}
#[test]
fn directory_unsupported_layout_releases_foreground_and_preserves_handles() {
    use aluminos_ext4::{ReadSession, SessionEvent};
    let (disk, state) = setup();
    let disk = clean_disk(disk);
    let (session, file) = ReadSession::from_handle(open_file(disk)).unwrap();
    let mut session = session.into_writable().ok().unwrap();
    patch_named_inode(&state, "/", 2, |raw| raw[33] |= 0x08); // EXT4_ENCRYPT_FL
    // Inode opens, unlike path walks, can encounter an indexed directory
    // for the first time at enumeration.
    session.open_inode(2).unwrap();
    let SessionEvent::Opened(root, _) = session_event(&mut session) else { panic!("root") };
    session.read_directory(root, None).unwrap();
    loop {
        match session.poll() {
            Ok(None) => continue,
            Err(Error::Unsupported) => break,
            _ => panic!("unexpected listing result"),
        }
    }
    session.metadata(file).unwrap();
    session.close(root).unwrap();
    session.close(file).unwrap();
    assert!(session.release().is_ok());
}

#[test]
fn directory_io_failure_never_publishes_entries_or_returns_clean_owner(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,_)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    state.borrow_mut().fail_read=true;session.read_directory(root,None).unwrap();let mut failed=false;for _ in 0..1000{match session.poll(){Ok(None)=>{},Err(Error::Io(_))=>{failed=true;break},_=>panic!("failed read published entries")}}assert!(failed);assert!(session.release().is_err());
}

#[test]
fn stat_snapshots_follow_alias_links_size_times_and_unlinked_lifetime(){
    use aluminos_ext4::{ReadSession,SessionEvent,Timestamp};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    let mut options=create_options();options.uid=0x12345678;options.gid=0xfedcba98;options.generation=42;options.nanoseconds=123456789;
    session.create(root,"stat-file",options).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));session.open_path("/stat-file").unwrap();let SessionEvent::Opened(first,_)=session_event(&mut session)else{panic!("file")};
    session.open_path("/stat-file").unwrap();let SessionEvent::Opened(second,_)=session_event(&mut session)else{panic!("alias")};
    let before=state.borrow().polls;let stat=session.metadata(first).unwrap();assert_eq!(stat,session.metadata(second).unwrap());assert_eq!((stat.uid,stat.gid,stat.generation,stat.mode,stat.links,stat.size,stat.sectors),(options.uid,options.gid,42,options.mode,1,0,0));assert_eq!(stat.created,Some(Timestamp{seconds:options.seconds as i64,nanoseconds:options.nanoseconds}));assert_eq!(state.borrow().polls,before);
    session.append(first,b"metadata",123456790,999).unwrap();assert_eq!(session.metadata(first),Err(Error::State));assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
    let written=session.metadata(second).unwrap();assert_eq!(written.size,8);assert_eq!(written.sectors,8);assert_eq!(written.modified,Timestamp{seconds:123456790,nanoseconds:999});assert_eq!(written.accessed,stat.accessed);
    session.link(root,"stat-file",root,"stat-alias",123456791,111).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Linked{..}));assert_eq!(session.metadata(first).unwrap().links,2);assert_eq!(session.metadata(second).unwrap().changed,Timestamp{seconds:123456791,nanoseconds:111});
    for name in ["stat-file","stat-alias"]{session.unlink(root,name,123456792,222).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
    assert_eq!(session.metadata(first).unwrap().links,0);assert_eq!(session.metadata(first),session.metadata(second));
    session.truncate(first,0,123456793,333).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Truncated{..}));let stat=session.metadata(second).unwrap();assert_eq!((stat.links,stat.size,stat.sectors),(0,0,0));assert_eq!(stat.modified,Timestamp{seconds:123456793,nanoseconds:333});
    session.close(first).unwrap();assert_eq!(session.metadata(first),Err(Error::State));session.close(second).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==second));session.close(root).unwrap();session.close(old).unwrap();assert!(session.release().is_ok());
}

#[test]
fn path_stat_and_lstat_share_resolution_without_following_final_links_when_disabled(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for orphan in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        for (name,target) in [("target","lost+found/nested"),("dir-link","lost+found"),("dangling","missing"),("loop","loop"),("root-link","/")]{session.symlink(root,name,target.as_bytes(),create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));}
        if orphan{session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        let writes=state.borrow().writes;let stable=state.borrow().stable.clone();
        for follow in [false,true,false,true]{
            for path in ["/lost+found/nested","/dir-link/nested"]{session.path_metadata(path,follow).unwrap();let SessionEvent::Metadata(stat)=session_event(&mut session)else{panic!("stat")};assert_eq!((stat.inode,stat.mode&0xf000,stat.size),(13,0x8000,69632));}
            session.path_metadata("/",follow).unwrap();let SessionEvent::Metadata(stat)=session_event(&mut session)else{panic!("root stat")};assert_eq!(stat,session.metadata(root).unwrap());
        }
        for (name,length) in [("target",17),("dir-link",10),("dangling",7),("loop",4),("root-link",1)]{session.path_metadata(&format!("/{name}"),false).unwrap();let SessionEvent::Metadata(stat)=session_event(&mut session)else{panic!("lstat")};assert_eq!((stat.mode&0xf000,stat.size,stat.links),(0xa000,length,1));}
        session.path_metadata("/target",true).unwrap();let SessionEvent::Metadata(stat)=session_event(&mut session)else{panic!("target")};assert_eq!(stat.inode,13);
        session.path_metadata("/root-link",true).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Metadata(stat) if stat.inode==2));
        for (path,follow,error) in [("/dangling",true,Error::NotFound),("/loop",true,Error::SymlinkLoop),("/loop/child",false,Error::SymlinkLoop),("/missing",false,Error::NotFound),("/lost+found/nested/child",true,Error::NotDirectory)]{
            session.path_metadata(path,follow).unwrap();let mut failed=false;for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(e)=>{assert_eq!(e,error);failed=true;break},_=>panic!("unexpected stat result")}}assert!(failed);
            assert_eq!(session.metadata(old).unwrap().links,if orphan{0}else{1});
        }
        for (path,follow,kind) in [("target",false,0xa000),("target",true,0x8000),("dir-link/nested",false,0x8000),(".",true,0x4000),("..",true,0x4000)] {
            session.relative_metadata(root,path,follow).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Metadata(stat) if stat.mode&0xf000==kind));
        }
        assert_eq!(state.borrow().writes,writes);assert_eq!(state.borrow().stable,stable);
        session.close(root).unwrap();session.close(old).unwrap();if orphan{assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==old));}assert!(session.release().is_ok());
    }
}
#[test]
fn path_stat_does_not_consume_or_require_descriptor_slots(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,_)=setup();let disk=clean_disk(disk);let (session,first)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();let mut ids=vec![first];
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};ids.push(root);
    for _ in 2..4096{session.open_inode(12).unwrap();let SessionEvent::Opened(id,_)=session_event(&mut session)else{panic!("alias")};ids.push(id);}
    assert!(matches!(session.open_inode(12),Err(Error::Io(Io::Resources))));
    for _ in 0..70{session.path_metadata("/extent-probe",true).unwrap();let SessionEvent::Metadata(stat)=session_event(&mut session)else{panic!("stat at capacity")};assert_eq!(stat,session.metadata(first).unwrap());}
    for _ in 0..70{session.relative_metadata(root,"extent-probe",true).unwrap();let SessionEvent::Metadata(stat)=session_event(&mut session)else{panic!("relative stat at capacity")};assert_eq!(stat,session.metadata(first).unwrap());}
    for id in ids{session.close(id).unwrap();}assert!(session.release().is_ok());
}

#[test]
fn owner_orders_requests_and_reserves_results_until_consumed(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request,MAX_REQUESTS}};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut owner=Owner::new(session.into_writable().ok().unwrap()).ok().unwrap();
    let before=(state.borrow().polls,state.borrow().writes);
    let a=owner.submit(Request::Write{file,offset:Some(0),bytes:b"owner".to_vec(),seconds:123456789,nanos:0}).ok().unwrap();
    let b=owner.submit(Request::Read{file,offset:0,length:5}).ok().unwrap();let c=owner.submit(Request::Sync{file,data_only:false}).ok().unwrap();
    assert_eq!((state.borrow().polls,state.borrow().writes),before,"admission performed I/O");let mut ids=vec![a,b,c];
    for _ in 3..MAX_REQUESTS{ids.push(owner.submit(Request::Metadata(file)).ok().unwrap());}
    assert!(matches!(owner.submit(Request::Metadata(file)),Err((Error::Io(Io::Resources),_))));
    let mut completed=0;for _ in 0..10000{let polls=state.borrow().polls;if owner.poll(){completed+=1;}assert!(state.borrow().polls<=polls+2);if completed==MAX_REQUESTS{break}}
    assert_eq!(completed,MAX_REQUESTS);assert_eq!(owner.outstanding(),MAX_REQUESTS);assert!(matches!(owner.submit(Request::Metadata(file)),Err((Error::Io(Io::Resources),_))));
    for (index,id) in ids.into_iter().enumerate(){let (actual,event)=owner.take().unwrap();assert_eq!(actual,id);match (index,event.unwrap()){(0,SessionEvent::Written{bytes:5,..})=>{},(1,SessionEvent::Read(bytes))=>assert_eq!(bytes,b"owner"),(2,SessionEvent::Synced(found))=>assert_eq!(found,file),(3..,SessionEvent::Metadata(stat))=>assert_eq!(stat.inode,12),_=>panic!("wrong request completion")}}
    assert_eq!(owner.reserved_payload(),0);assert!(owner.take().is_none());assert!(!owner.failed());let mut session=owner.into_session().ok().unwrap();session.close(file).unwrap();assert!(session.release().is_ok());
}
#[test]
fn owner_payload_budget_counts_capacities_and_unconsumed_reads(){
    use aluminos_ext4::{ReadSession,owner::{Owner,Request,MAX_PAYLOAD_BYTES,MAX_REQUESTS}};
    let (disk,_)=setup();let disk=clean_disk(disk);let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut owner=Owner::new(session.into_writable().ok().unwrap()).ok().unwrap();
    let mut oversized=Vec::with_capacity(MAX_PAYLOAD_BYTES+1);oversized.push(1);let pointer=oversized.as_ptr();
    let Err((Error::Io(Io::Resources),Request::Write{bytes,..}))=owner.submit(Request::Write{file,offset:Some(0),bytes:oversized,seconds:123456789,nanos:0})else{panic!("capacity admission")};assert_eq!(bytes.as_ptr(),pointer);assert_eq!(owner.outstanding(),0);
    let read_slots=(MAX_PAYLOAD_BYTES/aluminos_ext4::MAX_READ_BYTES).min(MAX_REQUESTS.saturating_sub(1));
    for _ in 0..read_slots{assert!(owner.submit(Request::Read{file,offset:0,length:aluminos_ext4::MAX_READ_BYTES}).is_ok());}
    let mut total_slots=read_slots;
    let rem_payload=MAX_PAYLOAD_BYTES-read_slots*aluminos_ext4::MAX_READ_BYTES;
    if rem_payload>0 {
        let mut filler=Vec::with_capacity(rem_payload);filler.push(1);
        assert!(owner.submit(Request::Write{file,offset:Some(0),bytes:filler,seconds:123456789,nanos:0}).is_ok());
        total_slots+=1;
    }
    assert_eq!(owner.reserved_payload(),MAX_PAYLOAD_BYTES);assert!(matches!(owner.submit(Request::Read{file,offset:0,length:1}),Err((Error::Io(Io::Resources),_))));
    let mut completed=0;for _ in 0..20000{if owner.poll(){completed+=1}if completed==total_slots{break}}assert_eq!(completed,total_slots);assert_eq!(owner.reserved_payload(),MAX_PAYLOAD_BYTES);
    assert!(owner.take().unwrap().1.is_ok());assert_eq!(owner.reserved_payload(),MAX_PAYLOAD_BYTES-aluminos_ext4::MAX_READ_BYTES);assert!(owner.submit(Request::Read{file,offset:0,length:1}).is_ok());
    while owner.take().is_some(){}for _ in 0..1000{if owner.poll(){break}}assert!(owner.take().unwrap().1.is_ok());for _ in 0..10000{if !owner.has_background_reads(){break}assert!(!owner.poll());}let mut session=owner.into_session().ok().unwrap();session.close(file).unwrap();assert!(session.release().is_ok());
}
#[test]
fn partial_read_backing_reservations_survive_completion_and_release_on_take(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,_)=setup();let disk=clean_disk(disk);
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();
    let mut owner=Owner::new(session.into_writable().ok().unwrap()).ok().unwrap();
    // Partial data, EOF, then a stale-handle error all use the same reservation
    // lifecycle. Accepted operations cannot be cancelled by dropping a ticket.
    for (offset,length,expected) in [(0,4095,Some(4095)),(u64::MAX,1,Some(0))] {
        owner.submit(Request::Read{file,offset,length}).ok().unwrap();
        assert_eq!(owner.reserved_payload(),4096);
        for _ in 0..10000{if owner.poll(){break}}
        assert_eq!(owner.reserved_payload(),4096);
        let (_,result)=owner.take().expect("read completion");
        let Ok(SessionEvent::Read(bytes))=result else{panic!("read result")};
        assert_eq!(Some(bytes.len()),expected);assert!(bytes.capacity()<=4096);
        assert_eq!(owner.reserved_payload(),0);
    }
    owner.submit(Request::Close(file)).ok().unwrap();
    for _ in 0..10000{if owner.poll(){break}}assert!(owner.take().unwrap().1.is_ok());
    owner.submit(Request::Read{file,offset:0,length:4095}).ok().unwrap();
    assert_eq!(owner.reserved_payload(),4096);
    for _ in 0..10000{if owner.poll(){break}}
    assert!(owner.take().unwrap().1.is_err());assert_eq!(owner.reserved_payload(),0);
}
#[test]
fn owner_uncertain_write_failure_poisoning_drains_every_accepted_request_once(){
    use aluminos_ext4::{ReadSession,owner::{Owner,Request}};
    for flush in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut owner=Owner::new(session.into_writable().ok().unwrap()).ok().unwrap();
        if flush{state.borrow_mut().fail_flush=true}else{state.borrow_mut().fail_write=true}
        let first=owner.submit(Request::Write{file,offset:Some(0),bytes:b"bad".to_vec(),seconds:123456789,nanos:0}).ok().unwrap();let second=owner.submit(Request::Read{file,offset:0,length:3}).ok().unwrap();
        let mut completed=0;for _ in 0..10000{if owner.poll(){completed+=1}if completed==2{break}}assert_eq!(completed,2);let (id,result)=owner.take().unwrap();assert_eq!(id,first);assert!(matches!(result,Err(Error::Io(_))));let (id,result)=owner.take().unwrap();assert_eq!(id,second);assert!(matches!(result,Err(Error::State)));assert!(owner.take().is_none());assert_eq!(owner.reserved_payload(),0);assert!(owner.failed());
        // The rejected second request must not overwrite the original I/O error.
        assert!(matches!(owner.failure(), Some((_, Error::Io(_)))));
        assert!(matches!(owner.submit(Request::Close(file)),Err((Error::State,_))));assert!(owner.into_session().is_err());
    }
}
#[test]
fn owner_preserves_session_after_lookup_error_and_waits_for_orphan_close(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,_)=setup();let disk=clean_disk(disk);let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};let mut owner=Owner::new(session).ok().unwrap();
    let requests=[Request::Open{path:"/missing".into(),kind:aluminos_ext4::OpenKind::Regular,follow:true},Request::Remove{directory:root,name:"extent-probe".into(),directory_entry:false,seconds:123456789,nanos:0},Request::Read{file,offset:0,length:4},Request::Close(file),Request::Close(root)];
    let ids:Vec<_>=requests.into_iter().map(|r|owner.submit(r).ok().unwrap()).collect();let mut index=0;
    for _ in 0..10000{owner.poll();if let Some((id,result))=owner.take(){assert_eq!(id,ids[index]);match(index,result){(0,Err(Error::NotFound))=>{},(1,Ok(SessionEvent::Unlinked{..}))=>{},(2,Ok(SessionEvent::Read(bytes)))=>assert_eq!(bytes,b"RRRR"),(3,Ok(SessionEvent::Closed(id)))=>assert_eq!(id,file),(4,Ok(SessionEvent::Closed(id)))=>assert_eq!(id,root),_=>panic!("orphan queue outcome")};index+=1;if index==ids.len(){break}}}
    assert_eq!(index,ids.len());assert!(!owner.failed());assert!(owner.into_session().ok().unwrap().release().is_ok());
}

#[test]
fn mailbox_keeps_capacity_until_client_consumes_and_rejects_foreign_tickets(){
    use aluminos_ext4::{ReadSession,owner::{Owner,Request,MAX_REQUESTS},mailbox::{Mailbox,Worker}};
    let (disk,_)=setup();let disk=clean_disk(disk);let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let owner=Owner::new(session.into_writable().ok().unwrap()).ok().unwrap();let mut worker=Worker::new(owner).ok().unwrap();
    let mut mailbox=Mailbox::new().unwrap();let mut foreign=Mailbox::new().unwrap();let mut tickets=Vec::new();
    for _ in 0..MAX_REQUESTS{tickets.push(mailbox.submit(Request::Read{file,offset:0,length:4}).ok().unwrap());}
    assert_eq!(mailbox.ready(tickets[0]),Ok(false));assert!(mailbox.take(tickets[0]).unwrap().is_none());assert!(matches!(foreign.take(tickets[0]),Err(Error::State)));
    while let Some(request)=mailbox.dispatch(){assert!(worker.accept(request).is_ok());}
    assert_eq!(mailbox.outstanding(),MAX_REQUESTS);assert_eq!(mailbox.reserved_payload(),MAX_REQUESTS*4096);assert!(mailbox.temporarily_full(&Request::Metadata(file)));assert!(!mailbox.temporarily_full(&Request::Write{file,offset:Some(0),bytes:vec![0;aluminos_ext4::owner::MAX_PAYLOAD_BYTES+1],seconds:0,nanos:0}));assert!(mailbox.submit(Request::Metadata(file)).is_err());
    // Independent reads may retire out of order, but every live ticket must
    // be delivered exactly once and keep its charge until the client takes it.
    let mut seen=vec![false;MAX_REQUESTS];let mut count=0;
    for _ in 0..10000{if let Some(reply)=worker.poll(){let index=tickets.iter().position(|&t|t==reply.ticket()).expect("admitted ticket");assert!(!seen[index]);seen[index]=true;let reply=foreign.publish(reply).err().unwrap();assert!(mailbox.publish(reply).is_ok());count+=1;if count==MAX_REQUESTS{break}}}assert_eq!(count,MAX_REQUESTS);assert!(seen.iter().all(|&v|v));
    assert!(mailbox.submit(Request::Metadata(file)).is_err());
    for ticket in tickets.into_iter().rev(){assert_eq!(mailbox.ready(ticket),Ok(true));assert!(matches!(mailbox.take(ticket),Ok(Some(Ok(aluminos_ext4::SessionEvent::Read(bytes)))) if bytes==b"RRRR"));assert!(matches!(mailbox.take(ticket),Err(Error::State)));assert_eq!(mailbox.ready(ticket),Err(Error::State));}
    for _ in 0..10000{if !worker.has_background_reads(){break}assert!(worker.poll().is_none());}
    assert!(!worker.has_background_reads());
    assert_eq!(mailbox.reserved_payload(),0);let mut session=worker.into_owner().ok().unwrap().into_session().ok().unwrap();session.close(file).unwrap();assert!(session.release().is_ok());
}
#[test]
fn mailbox_concurrent_clients_receive_only_their_results(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request},mailbox::{Mailbox,Worker}};
    use std::sync::{Mutex,Condvar,atomic::{AtomicUsize,Ordering}};
    let (disk,_)=setup();let disk=clean_disk(disk);let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let owner=Owner::new(session.into_writable().ok().unwrap()).ok().unwrap();let mut worker=Worker::new(owner).ok().unwrap();
    let mailbox=Mutex::new(Mailbox::new().unwrap());let changed=Condvar::new();let done=AtomicUsize::new(0);let deadline=std::time::Instant::now()+std::time::Duration::from_secs(30);
    std::thread::scope(|scope|{
        for client in 0..8{let mailbox=&mailbox;let changed=&changed;let done=&done;scope.spawn(move||{
            for iteration in 0..24{
                let length=1+client*24+iteration;let mut request=Request::Read{file,offset:0,length};
                let mut guard=mailbox.lock().unwrap();let ticket=loop{match guard.submit(request){Ok(ticket)=>break ticket,Err((Error::Io(Io::Resources),returned))=>{request=returned;assert!(std::time::Instant::now()<deadline);guard=changed.wait_timeout(guard,std::time::Duration::from_millis(100)).unwrap().0},_=>panic!("admission")}};
                let result=loop{if let Some(result)=guard.take(ticket).unwrap(){break result}assert!(std::time::Instant::now()<deadline);guard=changed.wait_timeout(guard,std::time::Duration::from_millis(100)).unwrap().0};
                drop(guard);changed.notify_all();let SessionEvent::Read(bytes)=result.unwrap()else{panic!("client result")};assert_eq!(bytes,vec![b'R';length]);
            }done.fetch_add(1,Ordering::Release);
        });}
        while done.load(Ordering::Acquire)!=8{
            assert!(std::time::Instant::now()<deadline);
            let submission={mailbox.lock().unwrap().dispatch()};
            // Both accept and device polling happen after the guard is dropped.
            if let Some(submission)=submission{assert!(worker.accept(submission).is_ok());}
            if let Some(reply)=worker.poll(){assert!(mailbox.lock().unwrap().publish(reply).is_ok());changed.notify_all();}
            std::thread::yield_now();
        }
    });
    assert_eq!(mailbox.lock().unwrap().outstanding(),0);while worker.has_background_work(){assert!(worker.poll().is_none());}let mut session=worker.into_owner().ok().unwrap().into_session().ok().unwrap();session.close(file).unwrap();assert!(session.release().is_ok());
}
#[test]
fn mailbox_delivers_io_failure_to_each_waiting_client(){
    use aluminos_ext4::{ReadSession,owner::{Owner,Request},mailbox::{Mailbox,Worker}};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut worker=Worker::new(Owner::new(session.into_writable().ok().unwrap()).ok().unwrap()).ok().unwrap();let mut mailbox=Mailbox::new().unwrap();state.borrow_mut().fail_flush=true;
    let first=mailbox.submit(Request::Sync{file,data_only:false}).ok().unwrap();let second=mailbox.submit(Request::Read{file,offset:0,length:4}).ok().unwrap();
    while let Some(submission)=mailbox.dispatch(){assert!(worker.accept(submission).is_ok());}
    let mut count=0;for _ in 0..10000{if let Some(reply)=worker.poll(){assert!(mailbox.publish(reply).is_ok());count+=1;if count==2{break}}}assert_eq!(count,2);
    assert!(matches!(mailbox.take(first),Ok(Some(Err(Error::Io(_))))));assert!(matches!(mailbox.take(second),Ok(Some(Err(Error::State)))));
    // A request accepted after poisoning still receives a terminal reply.
    let third=mailbox.submit(Request::Metadata(file)).ok().unwrap();assert!(worker.accept(mailbox.dispatch().unwrap()).is_ok());assert!(mailbox.publish(worker.poll().unwrap()).is_ok());assert!(matches!(mailbox.take(third),Ok(Some(Err(Error::State)))));assert_eq!(mailbox.outstanding(),0);
    assert!(!worker.quiescent(),"failed owner still needs terminal service handling");
}

#[test]
fn queued_appends_retain_their_own_offsets_before_results_are_collected(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,_)=setup();let disk=clean_disk(disk);let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();
    let base=session.len(file).unwrap();let mut owner=Owner::new(session.into_writable().ok().unwrap()).ok().unwrap();
    let a=owner.submit(Request::Write{file,offset:None,bytes:b"one".to_vec(),seconds:123456789,nanos:0}).ok().unwrap();
    let b=owner.submit(Request::Write{file,offset:None,bytes:b"two!".to_vec(),seconds:123456790,nanos:0}).ok().unwrap();
    let mut results=Vec::new();
    for _ in 0..10000{owner.poll();while let Some(r)=owner.take(){results.push(r);}if results.len()==2{break}}
    assert_eq!(results.len(),2);
    for ((actual,event),(id,bytes,end)) in results.into_iter().zip([(a,3,base+3),(b,4,base+7)]) {
        assert_eq!(actual,id);
        assert!(matches!(event,Ok(SessionEvent::Written{file:f,bytes:n,next}) if f==file&&n==bytes&&next==end));
    }
    let mut session=owner.into_session().ok().unwrap();session.read_at(file,base,7).unwrap();
    assert!(matches!(session_event(&mut session),SessionEvent::Read(bytes) if bytes==b"onetwo!"));
    session.close(file).unwrap();assert!(session.release().is_ok());
}

#[test]
fn nofollow_rejects_only_final_symlinks_without_leaking_open_slots(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,original)=ReadSession::from_handle(open_file(disk)).unwrap();
    let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    for (name,target) in [("directory-alias",b"lost+found".as_slice()),("file-alias",b"lost+found/nested"),("missing-alias",b"missing")]{
        session.symlink(root,name,target,create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
    }
    let writes=state.borrow().writes;
    for index in 0..70 {
        if index%2==0 {session.open_path_options("/file-alias",aluminos_ext4::OpenKind::Regular,false).unwrap();}
        else {session.open_relative_options(root,"missing-alias",aluminos_ext4::OpenKind::Regular,false).unwrap();}
        let mut rejected=false;for _ in 0..10000 {match session.poll(){Ok(None)=>{},Err(Error::SymlinkLoop)=>{rejected=true;break},_=>panic!("nofollow accepted final symlink")}}
        assert!(rejected);assert!(session.metadata(root).is_ok());
    }
    // Nofollow applies to the final component; traversal through a symlink to
    // a directory still resolves normally, including relative openat.
    for relative in [false,true] {
        if relative {session.open_relative_options(root,"directory-alias/nested",aluminos_ext4::OpenKind::Regular,false).unwrap();}
        else {session.open_path_options("/directory-alias/nested",aluminos_ext4::OpenKind::Regular,false).unwrap();}
        let SessionEvent::Opened(file,_)=session_event(&mut session)else{panic!("intermediate symlink")};
        assert!(session.len(file).unwrap()>0);session.close(file).unwrap();
    }
    session.open_path_options("/file-alias",aluminos_ext4::OpenKind::Regular,true).unwrap();let SessionEvent::Opened(file,_)=session_event(&mut session)else{panic!("follow")};session.close(file).unwrap();
    session.open_path_options("/directory-alias",aluminos_ext4::OpenKind::Directory,false).unwrap();let mut rejected=false;
    for _ in 0..10000 {match session.poll(){Ok(None)=>{},Err(Error::SymlinkLoop)=>{rejected=true;break},_=>panic!("nofollow directory symlink")}}assert!(rejected);
    assert_eq!(state.borrow().writes,writes,"resolution must not mutate disk");
    session.close(root).unwrap();session.close(original).unwrap();assert!(session.release().is_ok());
}

#[test]
fn mounted_root_opens_regular_or_directory_without_a_separate_stat(){
    use aluminos_ext4::{ReadMount,OpenKind,FileKind,SessionEvent};
    fn event(session:&mut aluminos_ext4::ReadSession<Disk>)->SessionEvent {
        for _ in 0..10000{if let Some(event)=session.poll().unwrap(){return event}}panic!("mounted operation timeout")
    }
    let (disk,state)=setup();let disk=clean_disk(disk);let writes=state.borrow().writes;
    let mut mount=ReadMount::start(disk).unwrap();let mut session=None;
    for _ in 0..10000 {if let Some(done)=mount.poll().unwrap(){session=Some(done);break}}
    let mut session=session.expect("mount root");
    session.open_path_options("/",OpenKind::Any,false).unwrap();
    let SessionEvent::Opened(root,_)=event(&mut session)else{panic!("root")};assert_eq!(session.metadata(root).unwrap().inode,2);
    for (path,relative,kind) in [("/lost+found",false,FileKind::Directory),("lost+found/nested",true,FileKind::Regular),(".",true,FileKind::Directory),("lost+found/..",true,FileKind::Directory)] {
        if relative{session.open_relative_options(root,path,OpenKind::Any,true).unwrap();}else{session.open_path_options(path,OpenKind::Any,true).unwrap();}
        let SessionEvent::Opened(file,_)=event(&mut session)else{panic!("generic open")};assert_eq!(session.kind(file).unwrap(),kind);
        if kind==FileKind::Directory {assert_eq!(session.read_at(file,0,8),Err(Error::Unsupported));}
        else {session.read_at(file,0,8).unwrap();assert!(matches!(event(&mut session),SessionEvent::Read(bytes) if bytes.len()==8));}
        session.close(file).unwrap();
    }
    // Explicit type requirements remain enforced and do not poison the mount.
    assert_eq!(session.open_path_options("/",OpenKind::Regular,true),Err(Error::Unsupported));
    for (path,kind) in [("/lost+found",OpenKind::Regular),("/extent-probe",OpenKind::Directory)] {
        session.open_path_options(path,kind,true).unwrap();let mut rejected=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(e) if e==if kind==OpenKind::Directory{Error::NotDirectory}else{Error::Unsupported}=>{rejected=true;break},_=>panic!("wrong kind accepted")}}assert!(rejected);
    }
    session.close(root).unwrap();assert!(session.release().is_ok());assert_eq!(state.borrow().writes,writes);
}


#[test]
fn positioned_writes_create_and_extend_durable_file_without_append_flag(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);
    let (session,original)=ReadSession::from_handle(open_file(disk)).unwrap();
    let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.create(root,"positioned",create_options()).unwrap();
    assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
    session.open_path("/positioned").unwrap();let SessionEvent::Opened(file,_)=session_event(&mut session)else{panic!("file")};
    session.open_path("/positioned").unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session)else{panic!("alias")};
    let mut expected=Vec::new();
    for (id,input) in [(file,&b"first"[..]),(alias,&[b'z';5000][..]),(file,&b"last"[..])]{
        let offset=expected.len() as u64;expected.extend_from_slice(input);
        session.overwrite_at(id,offset,input,301,0).unwrap();
        assert!(matches!(session_event(&mut session),SessionEvent::Written{file:f,bytes,next}
            if f==id&&bytes==input.len()&&next==expected.len() as u64));
        assert_eq!(session.len(file),Ok(expected.len() as u64));assert_eq!(session.len(alias),session.len(file));
        session.read_at(alias,0,expected.len()).unwrap();
        assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==expected));
        assert!(state.borrow().volatile.is_empty());
        assert_eq!(read_named(fresh_stable(state.borrow().stable.clone()),"/positioned"),expected);
    }
    let writes=state.borrow().writes;
    assert_eq!(session.overwrite_at(file,u64::MAX,b"overflow",302,0),Err(Error::Unsupported));
    assert_eq!(state.borrow().writes,writes);
    session.overwrite_at(alias,1,b"IX",302,0).unwrap();
    assert!(matches!(session_event(&mut session),SessionEvent::Written{next:3,bytes:2,..}));
    expected[1..3].copy_from_slice(b"IX");
    session.read_at(file,0,expected.len()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==expected));
    for id in [file,alias,root,original]{session.close(id).unwrap();}
    assert!(session.release().is_ok());
    assert_eq!(read_named(fresh_stable(state.borrow().stable.clone()),"/positioned"),expected);
    let path=save_image(&state.borrow(),"positioned-eof");
    let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();
    assert!(check.status.success(),"{:?}",check);
}

#[test]
fn crossing_eof_updates_prefix_and_growth_in_one_durable_transaction(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for (length,offset,count) in [(137,17,200),(4096,0,5000),(5000,17,6000),(8192,4095,5000),(5000,4999,65536)]{
        let (disk,state)=setup();let disk=clean_disk(disk);
        let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.truncate(file,0,300,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Truncated{..}));
        session.append(file,&vec![b'R';length as usize],300,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
        session.open_inode(12).unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session)else{panic!("alias")};
        session.read_at(alias,0,length as usize).unwrap();let SessionEvent::Read(expected)=session_event(&mut session)else{panic!("read")};let mut expected=expected.into_vec().unwrap();
        let input:Vec<_>=(0..count).map(|i|(i%251) as u8).collect();
        expected.resize(offset as usize+count,0);expected[offset as usize..].copy_from_slice(&input);
        session.overwrite_at(file,offset,&input,301,0).unwrap();
        assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes,next,..} if bytes==count&&next==expected.len() as u64));
        assert_eq!(session.len(alias),Ok(expected.len() as u64));
        for begin in (0..expected.len()).step_by(65536){
            let end=(begin+65536).min(expected.len());session.read_at(alias,begin as u64,end-begin).unwrap();
            assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==expected[begin..end]));
        }
        assert!(state.borrow().volatile.is_empty());
        for id in [file,alias]{session.close(id).unwrap();}assert!(session.release().is_ok());
        assert_eq!(read_named(fresh_stable(state.borrow().stable.clone()),"/extent-probe"),expected);
        let path=save_image(&state.borrow(),"crossing-eof");
        let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
    }
}
#[test]
fn crossing_eof_power_cuts_never_publish_only_the_overwritten_prefix(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.truncate(file,0,300,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Truncated{..}));
    session.append(file,&[b'R';5000],300,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
    let original=read_named(fresh_stable(state.borrow().stable.clone()),"/extent-probe");
    let mut expected=original.clone();expected.resize(9017,0);expected[17..].fill(b'W');
    session.overwrite_at(file,17,&[b'W';9000],301,0).unwrap();
    let mut cuts=Vec::new();let mut finished=false;
    for _ in 0..10000 {
        let done=session.poll().unwrap();let ack=matches!(done,Some(SessionEvent::Written{..}));
        assert!(done.is_none()||ack);let s=state.borrow();cuts.push((s.stable.clone(),ack));
        let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,ack));
        if ack{finished=true;break}
    }
    assert!(finished);
    for (stable,ack) in cuts {
        let dirty=stable[&2][96]&4!=0;let disk=fresh_stable(stable);
        let actual=read_named(if dirty{clear_orphans(disk)}else{disk},"/extent-probe");
        assert!(actual==original||actual==expected);if ack{assert_eq!(actual,expected);}
    }
}
#[test]
fn crossing_eof_io_errors_never_acknowledge(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for flush in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);
        let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.truncate(file,0,300,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Truncated{..}));
    session.append(file,&[b'R';5000],300,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
        {let mut s=state.borrow_mut();s.fail_flush=flush;s.fail_write=!flush;}
        session.overwrite_at(file,17,&[b'W';9000],301,0).unwrap();let mut failed=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(_)=>{failed=true;break},Ok(Some(_))=>panic!("failed growth acknowledged")}}
        assert!(failed);assert!(session.release().is_err());let stable=state.borrow().stable.clone();let dirty=stable[&2][96]&4!=0;let disk=fresh_stable(stable);
        drop(if dirty{clear_orphans(disk)}else{disk});
    }
}

#[test]
fn crossing_eof_sparse_prefix_allocates_hole_and_extension_together(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.truncate(file,8192,300,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Truncated{..}));
    session.read_at(file,0,8192).unwrap();let SessionEvent::Read(before)=session_event(&mut session)else{panic!("read")};
    session.overwrite_at(file,4095,&[b'W';5000],301,0).unwrap();
    assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes:5000,next:9095,..}));
    assert_eq!(session.len(file),Ok(9095));
    let mut expected=before.into_vec().unwrap();expected.resize(9095,0);expected[4095..].fill(b'W');
    session.read_at(file,0,9095).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==expected));
    session.close(file).unwrap();assert!(session.release().is_ok());
    assert_eq!(read_contents(fresh_stable(state.borrow().stable.clone())),expected);
}

#[test]
fn non_directory_paths_report_type_errors_without_poisoning_or_leaking_handles(){
    use aluminos_ext4::{ReadSession,SessionEvent,OpenKind};
    let (disk,state)=setup();let disk=clean_disk(disk);
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.symlink(root,"regular-link",b"extent-probe",create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
    let writes=state.borrow().writes;
    for cycle in 0..70{
        for path in ["/extent-probe/child","/regular-link/child"]{
            if cycle%2==0{session.open_path_options(path,OpenKind::Any,true).unwrap();}
            else{session.path_metadata(path,false).unwrap();}
            let mut rejected=false;
            for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::NotDirectory)=>{rejected=true;break},_=>panic!("wrong ancestor error")}}
            assert!(rejected);
        }
        session.open_relative_options(root,"extent-probe/.",OpenKind::Any,true).unwrap();
        let mut rejected=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::NotDirectory)=>{rejected=true;break},_=>panic!("dot traversed regular inode")}}
        assert!(rejected);
        assert_eq!(session.open_relative(file,"child",false),Err(Error::NotDirectory));
        assert_eq!(session.relative_metadata(file,"child",true),Err(Error::NotDirectory));
        session.open_relative(root,"extent-probe",false).unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session)else{panic!("open after rejection")};
        session.close(alias).unwrap();
    }
    assert_eq!(state.borrow().writes,writes);
    for id in [file,root]{session.close(id).unwrap();}assert!(session.release().is_ok());
}

#[test]
fn exclusive_create_open_holds_fifo_until_the_new_inode_is_open(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();
    let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    let mut owner=Owner::new(session).ok().unwrap();
    let requests=[
        Request::CreateOpen{directory:root,name:"lock".into(),options:create_options()},
        Request::Remove{directory:root,name:"lock".into(),directory_entry:false,seconds:123456790,nanos:0},
        Request::CreateOpen{directory:root,name:"lock".into(),options:create_options()},
        Request::CreateOpen{directory:root,name:"lock".into(),options:create_options()},
    ];
    let ids:Vec<_>=requests.into_iter().map(|r|owner.submit(r).ok().unwrap()).collect();
    let mut completed=0;for _ in 0..30000{if owner.poll(){completed+=1}if completed==4{break}}assert_eq!(completed,4);
    let mut files=Vec::new();
    for (index,id) in ids.into_iter().enumerate(){
        let (actual,result)=owner.take().unwrap();assert_eq!(actual,id);
        match (index,result){
            (0|2,Ok(SessionEvent::Opened(file,_)))=>files.push(file),
            (1,Ok(SessionEvent::Unlinked{directory}))=>assert_eq!(directory,root),
            (3,Err(Error::Exists))=>{},
            (index,Err(error))=>panic!("create/open completion {index}: {error:?}"),
            (index,Ok(_))=>panic!("wrong create/open event {index}"),
        }
    }
    assert!(!owner.failed());assert_eq!(owner.reserved_payload(),0);
    let mut session=owner.into_session().ok().unwrap();
    assert_ne!(session.metadata(files[0]).unwrap().inode,session.metadata(files[1]).unwrap().inode);
    assert_eq!(session.metadata(files[0]).unwrap().links,0);
    for (file,bytes) in [(files[0],b"old"),(files[1],b"new")]{
        session.overwrite_at(file,0,bytes,123456791,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes:3,..}));
        session.read_at(file,0,3).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==bytes));
    }
    session.close(files[0]).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Closed(_)));
    for id in [files[1],root,old]{session.close(id).unwrap();}assert!(session.release().is_ok());
    assert_eq!(read_named(fresh_stable(state.borrow().stable.clone()),"/lock"),b"new");
    let path=save_image(&state.borrow(),"exclusive-create-open");
    let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
}
#[test]
fn exclusive_create_open_reserves_descriptor_capacity_before_disk_mutation(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();
    let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    let mut files=vec![old,root];while files.len()<4096{session.open_inode(12).unwrap();let SessionEvent::Opened(id,_)=session_event(&mut session)else{panic!("alias")};files.push(id);}
    let writes=state.borrow().writes;let mut owner=Owner::new(session).ok().unwrap();
    owner.submit(Request::CreateOpen{directory:root,name:"must-not-exist".into(),options:create_options()}).ok().unwrap();
    assert!(owner.poll());assert!(matches!(owner.take().unwrap().1,Err(Error::Io(Io::Resources))));assert!(!owner.failed());
    assert_eq!(state.borrow().writes,writes);
    for _ in 0..10000{if !owner.has_background_reads(){break}assert!(!owner.poll());}
    assert!(!owner.has_background_reads());
    let mut session=owner.into_session().ok().unwrap();for file in files{session.close(file).unwrap();}assert!(session.release().is_ok());
}
#[test]
fn exclusive_create_open_does_not_publish_a_descriptor_after_failed_durability(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    for flush in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,_)=ReadSession::from_handle(open_file(disk)).unwrap();
        let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        {let mut s=state.borrow_mut();s.fail_flush=flush;s.fail_write=!flush;}
        let mut owner=Owner::new(session).ok().unwrap();
        owner.submit(Request::CreateOpen{directory:root,name:"failed".into(),options:create_options()}).ok().unwrap();
        let mut completed=false;for _ in 0..10000{if owner.poll(){completed=true;break}}
        assert!(completed);assert!(matches!(owner.take().unwrap().1,Err(Error::Io(_))));assert!(owner.failed());assert!(owner.into_session().is_err());
    }
}

#[test]
fn sparse_truncate_growth_preserves_prefix_and_allocation_across_aliases(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for length in [0,137,4096,5000]{
        let (disk,state)=setup();let disk=clean_disk(disk);
        let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.truncate(file,length,300,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Truncated{..}));
        session.open_inode(12).unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session)else{panic!("alias")};
        session.read_at(alias,0,length as usize).unwrap();let SessionEvent::Read(prefix)=session_event(&mut session)else{panic!("prefix")};
        let sectors=session.metadata(file).unwrap().sectors;
        for size in [length+17,9000,1024*1024]{
            session.truncate(file,size,301,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Truncated{size:n,..} if n==size));
            assert_eq!(session.len(alias),Ok(size));assert_eq!(session.metadata(alias).unwrap().sectors,sectors);
            for begin in (0..size as usize).step_by(65536){
                session.read_at(alias,begin as u64,65536).unwrap();let SessionEvent::Read(bytes)=session_event(&mut session)else{panic!("zero read")};
                for (i,b) in bytes.iter().copied().enumerate(){assert_eq!(b,prefix.get(begin+i).copied().unwrap_or(0));}
            }
        }
        for id in [file,alias]{session.close(id).unwrap();}assert!(session.release().is_ok());
        let bytes=read_named(fresh_stable(state.borrow().stable.clone()),"/extent-probe");assert_eq!(&bytes[..prefix.len()],prefix.as_ref());assert!(bytes[prefix.len()..].iter().all(|&b|b==0));
        let path=save_image(&state.borrow(),"sparse-truncate-growth");let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
    }
}
#[test]
fn sparse_truncate_growth_is_atomic_across_power_loss(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);
    // Valid partial EOF with nonzero physical bytes beyond it: growth must
    // erase that tail, not merely rely on our shrink having erased it earlier.
    patch_inode(&state,|raw|raw[4..8].copy_from_slice(&69600u32.to_le_bytes()));
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    let original=read_named(fresh_stable(state.borrow().stable.clone()),"/extent-probe");let mut expected=original.clone();expected.resize(90000,0);
    session.truncate(file,90000,301,0).unwrap();let mut cuts=Vec::new();let mut finished=false;
    for _ in 0..10000{
        let done=session.poll().unwrap();let ack=matches!(done,Some(SessionEvent::Truncated{size:90000,..}));assert!(done.is_none()||ack);
        let s=state.borrow();cuts.push((s.stable.clone(),ack));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,ack));
        if ack{finished=true;break}
    }
    assert!(finished);
    for (stable,ack) in cuts{let dirty=stable[&2][96]&4!=0;let disk=fresh_stable(stable);let actual=read_named(if dirty{clear_orphans(disk)}else{disk},"/extent-probe");assert!(actual==original||actual==expected);if ack{assert_eq!(actual,expected);}}
}

#[test]
fn sparse_growth_of_an_open_orphan_keeps_zero_data_and_reclaims_on_close(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
    let sectors=session.metadata(file).unwrap().sectors;let start=session.len(file).unwrap();
    session.truncate(file,1_000_000,123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Truncated{size:1_000_000,..}));
    assert_eq!(session.metadata(file).unwrap().sectors,sectors);assert_eq!(session.metadata(file).unwrap().links,0);
    session.read_at(file,start,4096).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==vec![0;4096]));
    session.close(file).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Closed(_)));
    session.close(root).unwrap();assert!(session.release().is_ok());
    let path=save_image(&state.borrow(),"sparse-orphan-growth");let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
}
#[test]
fn sparse_growth_write_and_flush_errors_never_acknowledge(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for flush in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        {let mut s=state.borrow_mut();s.fail_flush=flush;s.fail_write=!flush;}
        session.truncate(file,1_000_000,301,0).unwrap();let mut failed=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::Io(_))=>{failed=true;break},Ok(Some(SessionEvent::Truncated{..}))=>panic!("failed growth acknowledged"),_=>panic!("unexpected growth error")}}
        assert!(failed);assert!(session.release().is_err());
    }
}

#[test]
fn writes_beyond_eof_allocate_only_payload_and_zero_every_gap_byte(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for (size,offset) in [(0,17),(137,200),(137,4096),(137,8193),(4096,1_000_001),(5000,9000)]{
        let (disk,state)=setup();let disk=clean_disk(disk);
        let mut shrink=open_file(disk).truncate(size,300,0).unwrap();let mut done=None;for _ in 0..10000{if let Some(d)=shrink.poll().unwrap(){done=Some(d);break}}
        let disk=checkpoint(done.unwrap());
        let before=read_contents(fresh_stable(state.borrow().stable.clone()));
        let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_inode(12).unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session)else{panic!("alias")};
        let blocks=session.metadata(file).unwrap().sectors;
        session.overwrite_at(file,offset,b"gap-data",301,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes:8,next,..} if next==offset+8));
        assert_eq!(session.len(alias),Ok(offset+8));assert!(session.metadata(alias).unwrap().sectors<=blocks+16);
        for id in [file,alias]{session.close(id).unwrap();}assert!(session.release().is_ok());
        let mut expected=before;expected.resize(offset as usize,0);expected.extend_from_slice(b"gap-data");
        assert_eq!(read_contents(fresh_stable(state.borrow().stable.clone())),expected);
        let path=save_image(&state.borrow(),"gap-write");let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
    }
}
#[test]
fn gap_write_clears_physical_old_tail_atomically_across_power_cuts(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);patch_inode(&state,|raw|raw[4..8].copy_from_slice(&69600u32.to_le_bytes()));
    let original=read_contents(fresh_stable(state.borrow().stable.clone()));let mut expected=original.clone();expected.resize(90001,0);expected.extend_from_slice(b"new");
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.overwrite_at(file,90001,b"new",301,0).unwrap();let mut cuts=Vec::new();let mut finished=false;
    for _ in 0..10000{
        let done=session.poll().unwrap();let ack=matches!(done,Some(SessionEvent::Written{..}));assert!(done.is_none()||ack);
        let s=state.borrow();cuts.push((s.stable.clone(),ack));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,ack));if ack{finished=true;break}
    }
    assert!(finished);
    for (stable,ack) in cuts{let dirty=stable[&2][96]&4!=0;let disk=fresh_stable(stable);let actual=read_contents(if dirty{clear_orphans(disk)}else{disk});assert!(actual==original||actual==expected);if ack{assert_eq!(actual,expected);}}
}
#[test]
fn gap_write_rejects_preallocation_without_exposing_or_changing_it(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);patch_inode(&state,|raw|raw[4..8].copy_from_slice(&137u32.to_le_bytes()));
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();let writes=state.borrow().writes;
    session.overwrite_at(file,90000,b"bad",301,0).unwrap();let mut rejected=false;
    for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::Unsupported)=>{rejected=true;break},_=>panic!("preallocation exposed")}}
    assert!(rejected);assert_eq!(state.borrow().writes,writes);assert_eq!(session.len(file),Ok(137));
    session.read_at(file,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==b"RRRR"));
    session.close(file).unwrap();assert!(session.release().is_ok());
}

#[test]
fn allocation_failure_preserves_session_aliases_and_discards_staged_prefix(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);alter_allocation_bitmap(&state,0);
    let original=read_contents(fresh_stable(state.borrow().stable.clone()));
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_inode(12).unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session)else{panic!("alias")};
    let writes=state.borrow().writes;let before=state.borrow().stable.clone();
    for offset in [4096,4090,4096,4090]{
        session.overwrite_at(file,offset,&vec![b'X';5000],301,0).unwrap();let mut rejected=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::NoSpace)=>{rejected=true;break},_=>panic!("unexpected overwrite completion")}}
        assert!(rejected);assert_eq!(state.borrow().writes,writes);assert_eq!(state.borrow().stable,before);
        for id in [file,alias]{
            assert_eq!(session.len(id),Ok(original.len() as u64));
            session.read_at(id,4080,40).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==original[4080..4120]));
        }
    }
    session.overwrite_at(alias,0,b"safe",302,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes:4,..}));
    session.fdatasync(file).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Synced(_)));
    session.read_at(file,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==b"safe"));
    for id in [file,alias]{session.close(id).unwrap();}assert!(session.release().is_ok());
    let mut expected=original;expected[..4].copy_from_slice(b"safe");assert_eq!(read_contents(fresh_stable(state.borrow().stable.clone())),expected);
}
#[test]
fn overwrite_io_failure_still_poison_session_without_acknowledgement(){
    use aluminos_ext4::ReadSession;
    for failure in 0..3{
        let (disk,state)=setup();let disk=clean_disk(disk);
        let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        match failure{0=>state.borrow_mut().fail_read=true,1=>state.borrow_mut().fail_write=true,_=>state.borrow_mut().fail_flush=true}
        session.overwrite_at(file,0,b"never acknowledged",301,0).unwrap();let mut failed=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::Io(Io::Device))=>{failed=true;break},_=>panic!("unexpected overwrite completion")}}
        assert!(failed);assert_eq!(session.read_at(file,0,1),Err(Error::State));assert!(session.release().is_err());
    }
}

#[test]
fn sparse_overwrite_allocates_only_destination_and_preserves_size_and_neighbors(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for (offset,len) in [(4096,1),(4101,511),(4090,20),(4096,4096),(8188,4),(69620,10),(4090,5000),(4090,24000),(17,65536)]{
        let (disk,state)=setup();let disk=clean_disk(disk);
        let mut expected=read_contents(fresh_stable(state.borrow().stable.clone()));let original_len=expected.len();
        let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_inode(12).unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session)else{panic!("alias")};
        let sectors=session.metadata(file).unwrap().sectors;
        let input=vec![b'W';len];expected[offset as usize..offset as usize+len].copy_from_slice(&input);
        session.overwrite_at(file,offset,&input,301,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes,next,..} if bytes==len&&next==offset+len as u64));
        assert_eq!(session.len(alias),Ok(original_len as u64));assert_eq!(session.metadata(alias).unwrap().sectors,sectors+(0..17).filter(|b|b%2==1&&(*b as u64)*4096<offset+len as u64&&((*b+1) as u64)*4096>offset).count() as u64*8);
        for id in [file,alias]{session.close(id).unwrap();}assert!(session.release().is_ok());
        assert_eq!(read_contents(fresh_stable(state.borrow().stable.clone())),expected);
        let path=save_image(&state.borrow(),"sparse-overwrite");let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
    }
}
#[test]
fn sparse_overwrite_recovers_allocation_and_prefix_atomically(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);
    let original=read_contents(fresh_stable(state.borrow().stable.clone()));let mut expected=original.clone();expected[4090..28090].fill(b'W');
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.overwrite_at(file,4090,&[b'W';24000],301,0).unwrap();let mut cuts=Vec::new();let mut finished=false;
    for _ in 0..10000{
        let done=session.poll().unwrap();let ack=matches!(done,Some(SessionEvent::Written{..}));assert!(done.is_none()||ack);
        let s=state.borrow();cuts.push((s.stable.clone(),ack));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,ack));if ack{finished=true;break}
    }
    assert!(finished);
    for (stable,ack) in cuts{let dirty=stable[&2][96]&4!=0;let disk=fresh_stable(stable);let actual=read_contents(if dirty{clear_orphans(disk)}else{disk});assert!(actual==original||actual==expected);if ack{assert_eq!(actual,expected);}}
}

#[test]
fn mixed_write_reads_new_extent_nodes_before_commit(){
    let (disk,state)=setup();let disk=clean_disk(disk);
    let mut expected=read_named(fresh_stable(state.borrow().stable.clone()),"/root-full");
    let input=vec![b'M';expected.len()-34];expected[17..17+input.len()].copy_from_slice(&input);
    let mut op=open_named(disk,"/root-full").overwrite_at(17,&input,301,0).unwrap();let mut done=None;
    for _ in 0..10000{if let Some(value)=op.poll().unwrap(){done=Some(value);break}}
    let disk=checkpoint(done.expect("mixed root growth"));assert_eq!(read_named(disk,"/root-full"),expected);
    let path=save_image(&state.borrow(),"mixed-root-growth");let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
}
#[test]
fn second_hole_enospc_discards_first_allocation_and_all_staged_data(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);alter_allocation_bitmap(&state,3);
    let before=state.borrow().stable.clone();let writes=state.borrow().writes;
    let original=read_contents(fresh_stable(before.clone()));
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.overwrite_at(file,4090,&[b'M';13000],301,0).unwrap();let mut failed=false;
    for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::NoSpace)=>{failed=true;break},_=>panic!("second hole unexpectedly committed")}}
    assert!(failed);assert_eq!(state.borrow().writes,writes);assert_eq!(state.borrow().stable,before);
    session.read_at(file,4090,13000).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==original[4090..17090]));
    session.overwrite_at(file,0,b"safe",302,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes:4,..}));
    session.close(file).unwrap();assert!(session.release().is_ok());
}

#[test]
fn checked_open_enforces_owner_group_other_without_root_bypass(){
    use aluminos_ext4::{ReadSession,SessionEvent,OpenKind,OpenAccess};
    let (disk,state)=setup();let disk=clean_disk(disk);
    patch_inode(&state,|raw|{raw[..2].copy_from_slice(&0x81a0u16.to_le_bytes());raw[2..4].copy_from_slice(&42u16.to_le_bytes());raw[24..26].copy_from_slice(&7u16.to_le_bytes());raw[120..124].fill(0);});
    let (mut session,original)=ReadSession::from_handle(open_file(disk)).unwrap();let writes=state.borrow().writes;
    for _ in 0..20{for (uid,gid,requested,allowed) in [(42,9,6,true),(8,7,4,true),(8,7,2,false),(8,9,4,false),(0,0,4,false),(42,7,1,false)]{
        session.open_path_checked("/extent-probe",OpenKind::Regular,true,OpenAccess{uid,gid,requested}).unwrap();let mut completed=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Ok(Some(SessionEvent::Opened(file,_))) if allowed=>{session.close(file).unwrap();completed=true;break},Err(Error::Denied) if !allowed=>{completed=true;break},_=>panic!("incorrect access result")}}
        assert!(completed);
    }}
    assert_eq!(state.borrow().writes,writes);session.close(original).unwrap();assert!(session.release().is_ok());
}
#[test]
fn checked_open_checks_symlink_target_traversal_and_preserves_live_session(){
    use aluminos_ext4::{ReadSession,SessionEvent,OpenKind,OpenAccess};
    let (disk,state)=setup();let disk=clean_disk(disk);
    patch_named_inode(&state,"/lost+found",11,|raw|raw[..2].copy_from_slice(&0x4180u16.to_le_bytes())); // 0600, no search permission
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.symlink(root,"access-link",b"lost+found/missing",create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
    session.open_directory("/lost+found").unwrap();let SessionEvent::Opened(restricted,_)=session_event(&mut session)else{panic!("restricted")};
    let writes=state.borrow().writes;
    for path in ["..",".","missing"]{
        session.open_relative_checked(restricted,path,OpenKind::Any,true,OpenAccess{uid:0,gid:0,requested:4}).unwrap();let mut denied=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::Denied)=>{denied=true;break},_=>panic!("relative traversal bypassed permissions")}}
        assert!(denied);
    }
    session.close(restricted).unwrap();
    for path in ["/lost+found/missing","/access-link"]{
        session.open_path_checked(path,OpenKind::Any,true,OpenAccess{uid:0,gid:0,requested:4}).unwrap();let mut denied=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::Denied)=>{denied=true;break},_=>panic!("traversal disclosed child")}}
        assert!(denied);
    }
    session.open_path_checked("/extent-probe",OpenKind::Regular,true,OpenAccess{uid:0,gid:0,requested:4}).unwrap();let SessionEvent::Opened(opened,_)=session_event(&mut session)else{panic!("reopen")};
    assert_eq!(state.borrow().writes,writes);for id in [file,root,opened]{session.close(id).unwrap();}assert!(session.release().is_ok());
}

#[test]
fn checked_open_rejects_uninterpreted_inline_acl_storage(){
    use aluminos_ext4::{ReadSession,OpenKind,OpenAccess};
    let (disk,state)=setup();let disk=clean_disk(disk);
    patch_inode(&state,|raw|{raw[128..130].copy_from_slice(&32u16.to_le_bytes());raw[160..164].copy_from_slice(&0xea020000u32.to_le_bytes());});
    let (mut session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let writes=state.borrow().writes;
    session.open_path_checked("/extent-probe",OpenKind::Regular,true,OpenAccess{uid:0,gid:0,requested:4}).unwrap();let mut rejected=false;
    for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::Unsupported)=>{rejected=true;break},_=>panic!("xattrs silently ignored")}}
    assert!(rejected);assert_eq!(state.borrow().writes,writes);session.close(file).unwrap();assert!(session.release().is_ok());
}

#[test]
fn checked_create_open_rechecks_parent_and_binds_creation_identity(){
    use aluminos_ext4::{ReadSession,SessionEvent,OpenAccess,owner::{Owner,Request}};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();
    let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    let mut owner=Owner::new(session).ok().unwrap();let writes=state.borrow().writes;
    // requested=0 cannot bypass the required write+search check; a trusted
    // identity also cannot create an inode assigned to a different principal.
    for (uid,gid,options) in [(65537,70000,create_options()),(0,0,create_options())]{
        owner.submit(Request::CreateOpenChecked{directory:root,name:"checked".into(),options,access:OpenAccess{uid,gid,requested:0}}).ok().unwrap();
        assert!(owner.poll());assert!(matches!(owner.take().unwrap().1,Err(Error::Denied)));assert!(!owner.failed());assert_eq!(state.borrow().writes,writes);
    }
    let options=aluminos_ext4::CreateOptions{uid:0,gid:0,..create_options()};
    owner.submit(Request::CreateOpenChecked{directory:root,name:"checked".into(),options,access:OpenAccess{uid:0,gid:0,requested:0}}).ok().unwrap();
    let mut completed=false;for _ in 0..10000{if owner.poll(){completed=true;break}}assert!(completed);
    let Ok(SessionEvent::Opened(created,_))=owner.take().unwrap().1 else{panic!("checked creation")};
    let mut session=owner.into_session().ok().unwrap();assert_eq!(session.metadata(created).unwrap().uid,0);
    session.overwrite_at(created,0,b"checked",301,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes:7,..}));
    for id in [old,root,created]{session.close(id).unwrap();}assert!(session.release().is_ok());
    assert_eq!(read_named(fresh_stable(state.borrow().stable.clone()),"/checked"),b"checked");
}

#[test]
fn nonexclusive_open_or_create_holds_fifo_and_reuses_existing_inode(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();
    let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    let mut owner=Owner::new(session).ok().unwrap();
    let requests=[
        Request::OpenOrCreateChecked{directory:root,name:"lock".into(),create:Ok(aluminos_ext4::CreateOptions{uid:0,gid:0,..create_options()}),access:aluminos_ext4::OpenAccess{uid:0,gid:0,requested:6},follow:true},
        Request::Remove{directory:root,name:"lock".into(),directory_entry:false,seconds:123456790,nanos:0},
        Request::OpenOrCreateChecked{directory:root,name:"lock".into(),create:Ok(aluminos_ext4::CreateOptions{uid:0,gid:0,..create_options()}),access:aluminos_ext4::OpenAccess{uid:0,gid:0,requested:6},follow:true},
        Request::OpenOrCreateChecked{directory:root,name:"lock".into(),create:Ok(aluminos_ext4::CreateOptions{uid:0,gid:0,..create_options()}),access:aluminos_ext4::OpenAccess{uid:0,gid:0,requested:6},follow:true},
    ];
    let ids:Vec<_>=requests.into_iter().map(|r|owner.submit(r).ok().unwrap()).collect();
    let mut completed=0;for _ in 0..30000{if owner.poll(){completed+=1}if completed==4{break}}assert_eq!(completed,4);
    let mut files=Vec::new();
    for (index,id) in ids.into_iter().enumerate(){
        let (actual,result)=owner.take().unwrap();assert_eq!(actual,id);
        match (index,result){
            (0|2|3,Ok(SessionEvent::Opened(file,_)))=>files.push(file),
            (1,Ok(SessionEvent::Unlinked{directory}))=>assert_eq!(directory,root),
            (index,Err(error))=>panic!("create/open completion {index}: {error:?}"),
            (index,Ok(_))=>panic!("wrong create/open event {index}"),
        }
    }
    assert!(!owner.failed());assert_eq!(owner.reserved_payload(),0);
    let mut session=owner.into_session().ok().unwrap();
    assert_ne!(session.metadata(files[0]).unwrap().inode,session.metadata(files[1]).unwrap().inode);
    assert_eq!(session.metadata(files[0]).unwrap().links,0);
    assert_eq!(session.metadata(files[1]).unwrap().inode,session.metadata(files[2]).unwrap().inode);
    for (file,bytes) in [(files[0],b"old"),(files[1],b"new")]{
        session.overwrite_at(file,0,bytes,123456791,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes:3,..}));
        session.read_at(file,0,3).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==bytes));
    }
    session.close(files[0]).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Closed(_)));
    for id in [files[1],files[2],root,old]{session.close(id).unwrap();}assert!(session.release().is_ok());
    assert_eq!(read_named(fresh_stable(state.borrow().stable.clone()),"/lock"),b"new");
    let path=save_image(&state.borrow(),"nonexclusive-create-open");
    let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
}

#[test]
fn open_or_create_defers_creation_policy_until_absence(){
    use aluminos_ext4::{ReadSession,SessionEvent,OpenAccess,owner::{Owner,Request}};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();
    let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    let writes=state.borrow().writes;let mut owner=Owner::new(session).ok().unwrap();let mut files=vec![old,root];
    for (name,exists) in [("extent-probe",true),("missing",false)]{
        owner.submit(Request::OpenOrCreateChecked{directory:root,name:name.into(),create:Err(Error::Denied),access:OpenAccess{uid:65537,gid:70000,requested:4},follow:true}).ok().unwrap();
        let mut completed=false;for _ in 0..10000{if owner.poll(){completed=true;break}}assert!(completed);
        match owner.take().unwrap().1{Ok(SessionEvent::Opened(file,_)) if exists=>files.push(file),Err(Error::Denied) if !exists=>{},_=>panic!("creation policy applied to wrong case")}
        assert!(!owner.failed());assert_eq!(state.borrow().writes,writes);
    }
    let mut session=owner.into_session().ok().unwrap();for id in files{session.close(id).unwrap();}assert!(session.release().is_ok());
}
#[test]
fn open_or_create_dangling_symlink_never_replaces_link_or_creates_wrong_name(){
    use aluminos_ext4::{ReadSession,SessionEvent,OpenAccess,owner::{Owner,Request}};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();
    let mut session=session.into_writable().ok().unwrap();session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    let options=aluminos_ext4::CreateOptions{uid:0,gid:0,..create_options()};
    session.symlink(root,"dangling",b"absent-target",options).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
    let writes=state.borrow().writes;let before=state.borrow().stable.clone();let mut owner=Owner::new(session).ok().unwrap();
    owner.submit(Request::OpenOrCreateChecked{directory:root,name:"dangling".into(),create:Ok(options),access:OpenAccess{uid:0,gid:0,requested:6},follow:true}).ok().unwrap();
    let mut completed=false;for _ in 0..10000{if owner.poll(){completed=true;break}}assert!(completed);
    assert!(matches!(owner.take().unwrap().1,Err(Error::Unsupported)));assert!(!owner.failed());assert_eq!(state.borrow().writes,writes);assert_eq!(state.borrow().stable,before);
    let mut session=owner.into_session().ok().unwrap();session.readlink(root,"dangling").unwrap();assert!(matches!(session_event(&mut session),SessionEvent::ReadLink(b) if b==b"absent-target"));
    for id in [root,old]{session.close(id).unwrap();}assert!(session.release().is_ok());
}

#[test]
fn checked_stat_needs_search_not_file_read_or_open_slots(){
    use aluminos_ext4::{ReadSession,SessionEvent,OpenAccess,OpenKind};
    let (disk,state)=setup();let disk=clean_disk(disk);
    patch_inode(&state,|raw|raw[..2].copy_from_slice(&0x8000u16.to_le_bytes()));
    patch_named_inode(&state,"/lost+found",11,|raw|raw[..2].copy_from_slice(&0x4180u16.to_le_bytes()));
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    let access=OpenAccess{uid:0,gid:0,requested:4};let writes=state.borrow().writes;
    session.open_path_checked("/extent-probe",OpenKind::Regular,true,access).unwrap();
    let mut denied=false;for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::Denied)=>{denied=true;break},_=>panic!("unreadable open")}}assert!(denied);
    let mut slots=vec![file];for _ in 1..4096{session.open_directory("/").unwrap();let SessionEvent::Opened(id,_)=session_event(&mut session)else{panic!("root")};slots.push(id);}
    assert!(matches!(session.open_directory("/"),Err(Error::Io(aluminos_block::Error::Resources))));
    for _ in 0..70{
        session.path_metadata_checked("/extent-probe",true,access).unwrap();let SessionEvent::Metadata(stat)=session_event(&mut session)else{panic!("stat")};assert_eq!(stat.mode,0x8000);
        session.relative_metadata_checked(slots[1],"extent-probe",true,access).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Metadata(m) if m.inode==stat.inode));
    }
    session.path_metadata_checked("/lost+found/missing",true,access).unwrap();
    let mut denied=false;for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::Denied)=>{denied=true;break},_=>panic!("stat disclosed child")}}assert!(denied);
    assert_eq!(state.borrow().writes,writes);for id in slots{session.close(id).unwrap();}assert!(session.release().is_ok());
}

#[test]
fn checked_owner_stat_preserves_final_symlink_and_checks_target_search(){
    use aluminos_ext4::{ReadSession,SessionEvent,OpenAccess,owner::{Owner,Request}};
    let (disk,state)=setup();let disk=clean_disk(disk);
    patch_named_inode(&state,"/lost+found",11,|raw|raw[..2].copy_from_slice(&0x4180u16.to_le_bytes()));
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.symlink(root,"stat-link",b"lost+found/missing",create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
    let mut owner=Owner::new(session).ok().unwrap();let access=OpenAccess{uid:0,gid:0,requested:0};
    for relative in [false,true]{for follow in [false,true]{
        let request=if relative{Request::RelativeMetadataChecked{parent:root,path:"stat-link".into(),follow,access}}else{Request::PathMetadataChecked{path:"/stat-link".into(),follow,access}};
        owner.submit(request).ok().unwrap();for _ in 0..10000{if owner.poll(){break}}
        let result=owner.take().unwrap().1;
        if follow{assert!(matches!(result,Err(Error::Denied)))}else{assert!(matches!(result,Ok(SessionEvent::Metadata(m)) if m.mode&0xf000==0xa000))}
    }}
    let mut session=owner.into_session().ok().unwrap();session.close(root).unwrap();session.close(file).unwrap();assert!(session.release().is_ok());
}

#[test]
fn checked_remove_enforces_parent_and_sticky_ownership_without_root_bypass(){
    use aluminos_ext4::{ReadSession,SessionEvent,OpenAccess,owner::{Owner,Request}};
    for (mode,uid,allowed) in [(0x41ff,2000,true),(0x41ff,0,true),(0x41ff,3000,true),(0x41ed,3000,false),(0x41b6,2000,false),(0x41ff|0o1000,2000,true),(0x41ff|0o1000,3000,false),(0x41ff|0o1000,0,false),(0x41ff|0o1000,1000,true)]{
        let (disk,state)=setup();let disk=clean_disk(disk);
        patch_named_inode(&state,"/",2,|raw|{raw[..2].copy_from_slice(&(mode as u16).to_le_bytes());raw[2..4].copy_from_slice(&1000u16.to_le_bytes());raw[24..26].copy_from_slice(&1000u16.to_le_bytes());raw[120..124].fill(0);});
        let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        let mut options=create_options();options.uid=2000;options.gid=2000;
        session.symlink(root,"remove-link",b"extent-probe",options).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        let writes=state.borrow().writes;let mut owner=Owner::new(session).ok().unwrap();
        owner.submit(Request::RemoveChecked{directory:root,name:"remove-link".into(),directory_entry:false,seconds:123456790,nanos:0,access:OpenAccess{uid,gid:3000,requested:0}}).ok().unwrap();
        for _ in 0..10000{if owner.poll(){break}}
        let result=owner.take().unwrap().1;
        if allowed{assert!(matches!(result,Ok(SessionEvent::Unlinked{..})))}else{assert!(matches!(result,Err(Error::Denied)));assert_eq!(state.borrow().writes,writes)}
        assert!(!owner.failed());let mut session=owner.into_session().ok().unwrap();
        session.path_metadata("/extent-probe",true).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Metadata(m) if m.inode==12));
        session.close(root).unwrap();session.close(file).unwrap();assert!(session.release().is_ok());
    }
}

#[test]
fn checked_directory_creation_binds_identity_and_checks_parent_before_writes(){
    use aluminos_ext4::{ReadSession,SessionEvent,OpenAccess,owner::{Owner,Request}};
    let (disk,state)=setup();let disk=clean_disk(disk);
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    let mut owner=Owner::new(session).ok().unwrap();let writes=state.borrow().writes;
    // Existing names under a searchable, non-writable parent return Exists.
    // A final regular file is also a collision, not a directory to overwrite.
    for name in ["lost+found", "extent-probe"] {
        owner.submit(Request::CreateChecked{directory:root,name:name.into(),options:aluminos_ext4::CreateOptions{mode:0x41c0,uid:3000,gid:3000,..create_options()},access:OpenAccess{uid:3000,gid:3000,requested:0}}).ok().unwrap();
        for _ in 0..10000{if owner.poll(){break}}
        assert!(matches!(owner.take().unwrap().1,Err(Error::Exists)));
        assert_eq!(state.borrow().writes,writes);assert!(!owner.failed());
    }
    for (uid,owner_uid) in [(3000,3000),(0,3000)]{
        owner.submit(Request::CreateChecked{directory:root,name:"checked-directory".into(),options:aluminos_ext4::CreateOptions{mode:0x41c0,uid:owner_uid,gid:0,..create_options()},access:OpenAccess{uid,gid:0,requested:0}}).ok().unwrap();
        for _ in 0..10000{if owner.poll(){break}}
        assert!(matches!(owner.take().unwrap().1,Err(Error::Denied)));assert_eq!(state.borrow().writes,writes);assert!(!owner.failed());
    }
    owner.submit(Request::CreateChecked{directory:root,name:"checked-directory".into(),options:aluminos_ext4::CreateOptions{mode:0x41c0,uid:0,gid:0,..create_options()},access:OpenAccess{uid:0,gid:0,requested:0}}).ok().unwrap();
    for _ in 0..10000{if owner.poll(){break}}assert!(matches!(owner.take().unwrap().1,Ok(SessionEvent::Created{..})));
    let mut session=owner.into_session().ok().unwrap();
    session.path_metadata("/checked-directory",true).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Metadata(m) if m.mode==0x41c0&&m.uid==0&&m.gid==0&&m.links==2));
    session.rmdir(root,"checked-directory",123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
    session.close(root).unwrap();session.close(file).unwrap();assert!(session.release().is_ok());
}

#[test]
fn checked_creation_inherits_setgid_parent_for_files_and_nested_directories(){
    use aluminos_ext4::{ReadSession,SessionEvent,OpenAccess,OpenKind,owner::{Owner,Request}};
    let (disk,state)=setup();let disk=clean_disk(disk);
    patch_named_inode(&state,"/",2,|raw|{raw[..2].copy_from_slice(&0x45ffu16.to_le_bytes());raw[24..26].copy_from_slice(&77u16.to_le_bytes());raw[122..124].fill(0);});
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    let access=OpenAccess{uid:123,gid:456,requested:6};
    let options=aluminos_ext4::CreateOptions{mode:0x8180,uid:123,gid:456,..create_options()};
    let mut owner=Owner::new(session).ok().unwrap();
    for request in [
        Request::CreateOpenChecked{directory:root,name:"exclusive".into(),options,access},
        Request::OpenOrCreateChecked{directory:root,name:"ordinary".into(),create:Ok(options),access,follow:true},
        Request::CreateChecked{directory:root,name:"shared".into(),options:aluminos_ext4::CreateOptions{mode:0x41c0,..options},access},
    ]{owner.submit(request).ok().unwrap();}
    let mut count=0;for _ in 0..30000{if owner.poll(){count+=1}if count==3{break}}assert_eq!(count,3);
    let mut files=vec![file];for _ in 0..2{let Ok(SessionEvent::Opened(id,_))=owner.take().unwrap().1 else{panic!("file")};files.push(id);}
    assert!(matches!(owner.take().unwrap().1,Ok(SessionEvent::Created{..})));
    let mut session=owner.into_session().ok().unwrap();
    for name in ["/exclusive","/ordinary","/shared"]{
        session.path_metadata(name,true).unwrap();let SessionEvent::Metadata(m)=session_event(&mut session)else{panic!("stat")};
        assert_eq!((m.uid,m.gid),(123,77));assert_eq!(m.mode,if name=="/shared"{0x45c0}else{0x8180});
    }
    session.open_path_checked("/shared",OpenKind::Directory,true,access).unwrap();let SessionEvent::Opened(shared,_)=session_event(&mut session)else{panic!("directory")};
    let mut owner=Owner::new(session).ok().unwrap();
    owner.submit(Request::CreateChecked{directory:shared,name:"nested".into(),options:aluminos_ext4::CreateOptions{mode:0x41c0,..options},access}).ok().unwrap();
    for _ in 0..10000{if owner.poll(){break}}assert!(matches!(owner.take().unwrap().1,Ok(SessionEvent::Created{..})));
    let mut session=owner.into_session().ok().unwrap();session.path_metadata("/shared/nested",true).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Metadata(m) if m.gid==77&&m.mode==0x45c0));
    for id in files{session.close(id).unwrap();}session.close(shared).unwrap();session.close(root).unwrap();assert!(session.release().is_ok());
    let path=save_image(&state.borrow(),"checked-setgid");let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
}

#[test]
fn checked_readlink_requires_parent_search_but_never_follows_target(){
    use aluminos_ext4::{ReadSession,SessionEvent,OpenAccess,owner::{Owner,Request}};
    for (mode,allowed) in [(0x4049u16,true),(0x4124u16,false)]{
        let (disk,state)=setup();let disk=clean_disk(disk);
        patch_named_inode(&state,"/",2,|raw|raw[..2].copy_from_slice(&mode.to_le_bytes()));
        let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        session.symlink(root,"readlink",b"/lost+found/missing",create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        let writes=state.borrow().writes;let mut owner=Owner::new(session).ok().unwrap();
        owner.submit(Request::ReadLinkChecked{directory:root,name:"readlink".into(),access:OpenAccess{uid:123,gid:456,requested:4}}).ok().unwrap();
        for _ in 0..10000{if owner.poll(){break}}
        let result=owner.take().unwrap().1;
        if allowed{assert!(matches!(result,Ok(SessionEvent::ReadLink(bytes)) if bytes==b"/lost+found/missing"))}else{assert!(matches!(result,Err(Error::Denied)))}
        assert_eq!(state.borrow().writes,writes);assert!(!owner.failed());
        let mut session=owner.into_session().ok().unwrap();session.close(root).unwrap();session.close(file).unwrap();assert!(session.release().is_ok());
    }
}

#[test]
fn replacing_rename_preserves_open_victims_and_recovers_atomic_namespace(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for cross in [false,true]{for retained in [false,true]{for linked in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,victim)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        session.open_directory("/lost+found").unwrap();let SessionEvent::Opened(dir,_)=session_event(&mut session)else{panic!("dir")};let source=if cross{dir}else{root};let source_number=if cross{11}else{2};
        if linked{session.link(root,"extent-probe",root,"survivor",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Linked{..}));}
        session.create(source,"replacement",create_options()).unwrap();let SessionEvent::Created{inode,..}=session_event(&mut session)else{panic!("create")};
        session.open_inode(inode).unwrap();let SessionEvent::Opened(file,_)=session_event(&mut session)else{panic!("file")};
        session.append(file,b"new committed content",123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
        if !retained{session.close(victim).unwrap();}
        let before=state.borrow().stable.clone();let old=read_contents(fresh_stable(before.clone()));
        lookup_stat(&mut session,"/extent-probe").unwrap();
        lookup_stat(&mut session,if cross{"/lost+found/replacement"}else{"/replacement"}).unwrap();
        session.rename_to(source,"replacement",root,"extent-probe",123456791,0).unwrap();let mut cuts=Vec::new();let mut finished=false;
        for _ in 0..10000{
            let event=session.poll().unwrap();let ack=event.is_some();let s=state.borrow();
            cuts.push((s.stable.clone(),ack));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,ack));
            if let Some(event)=event{assert!(matches!(event,SessionEvent::Renamed{..}));finished=true;break;}
        }assert!(finished);
        session.read_at(file,0,100).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==b"new committed content"));
        if retained{
            session.read_at(victim,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==b"RRRR"));
            session.overwrite_at(victim,0,b"OLD!",123456792,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
            session.close(victim).unwrap();if !linked{assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==victim));}
        }
        for id in [file,root,dir]{session.close(id).unwrap();}assert!(session.release().is_ok());
        for (stable,ack) in cuts{
            // Recovery replays the transaction and drains any orphan left by lost handles.
            let dirty=stable[&2][96]&4!=0;let disk=fresh_stable(stable);let disk=if dirty{clear_orphans(disk)}else{disk};let image=disk.state.borrow().stable.clone();
            let new_name=directory_name(image.clone(),b"extent-probe").unwrap();
            let old_name=directory_name_at(image.clone(),source_number,b"replacement");
            if new_name==12{assert!(!ack);assert_eq!(old_name,Ok(inode));assert_eq!(read_named(fresh_stable(image),"/extent-probe"),old);}
            else{assert_eq!(new_name,inode);assert_eq!(old_name,Err(Error::NotFound));assert_eq!(read_named(fresh_stable(image.clone()),"/extent-probe"),b"new committed content");if linked{assert_eq!(read_named(fresh_stable(image),"/survivor"),old);}}
        }
        let path=save_image(&state.borrow(),&format!("replace-{cross}-{retained}-{linked}"));let check=std::process::Command::new("e2fsck").args(["-fn"]).arg(path).output().unwrap();assert!(check.status.success(),"{check:?}");
    }}}
}

#[test]
fn replacing_rename_rejects_distinct_directory_without_writes(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let (session,file)=ReadSession::from_handle(open_file(clean_disk(disk))).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.link(root,"extent-probe",root,"alias",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Linked{..}));
    for (old,new) in [("extent-probe","lost+found"),("lost+found","extent-probe")]{
        let writes=state.borrow().writes;session.rename_to(root,old,root,new,123456790,0).unwrap();let mut rejected=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::Unsupported)=>{rejected=true;break},Err(e)=>panic!("unexpected error {e:?}"),Ok(Some(_))=>panic!("unexpected successful rename")}}assert!(rejected);assert_eq!(state.borrow().writes,writes);
    }
    session.close(file).unwrap();session.close(root).unwrap();assert!(session.release().is_ok());
}

#[test]
fn replacing_symlinks_reclaims_inline_and_block_targets_without_following_them(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for length in [12,300]{
        let (disk,state)=setup();let (session,file)=ReadSession::from_handle(open_file(clean_disk(disk))).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        session.symlink(root,"victim",&vec![b'x';length],create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        session.symlink(root,"source",b"extent-probe",create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        session.rename_to(root,"source",root,"victim",123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Renamed{..}));
        session.readlink(root,"victim").unwrap();assert!(matches!(session_event(&mut session),SessionEvent::ReadLink(b) if b==b"extent-probe"));
        session.read_at(file,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==b"RRRR"));
        session.close(file).unwrap();session.close(root).unwrap();assert!(session.release().is_ok());
        let path=save_image(&state.borrow(),&format!("replace-symlink-{length}"));let check=std::process::Command::new("e2fsck").args(["-fn"]).arg(path).output().unwrap();assert!(check.status.success(),"{check:?}");
    }
}

#[test]
fn replacing_rename_io_errors_never_acknowledge_success(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for retained in [false,true]{for flush in [false,true]{
        let (disk,state)=setup();let (session,file)=ReadSession::from_handle(open_file(clean_disk(disk))).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        session.create(root,"source",create_options()).unwrap();let SessionEvent::Created{inode,..}=session_event(&mut session)else{panic!("create")};
        if !retained{session.close(file).unwrap();}
        {let mut s=state.borrow_mut();s.fail_write=!flush;s.fail_flush=flush;}
        session.rename_to(root,"source",root,"extent-probe",123456790,0).unwrap();let mut failed=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(_)=>{failed=true;break},Ok(Some(_))=>panic!("failed replace acknowledged")}}assert!(failed);assert!(session.release().is_err());
        let stable=state.borrow().stable.clone();let dirty=stable[&2][96]&4!=0;let disk=fresh_stable(stable);let disk=if dirty{clear_orphans(disk)}else{disk};let stable=disk.state.borrow().stable.clone();
        assert_eq!(directory_name(stable.clone(),b"source"),Ok(inode));assert_eq!(directory_name(stable,b"extent-probe"),Ok(12));
    }}
}

#[test]
fn replacing_rename_uses_owned_journal_with_an_existing_orphan(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for retained in [false,true]{for linked in [false,true]{
        let (disk,state)=setup();let (session,victim)=ReadSession::from_handle(open_file(clean_disk(disk))).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        session.open_path("/root-full").unwrap();let SessionEvent::Opened(orphan,_)=session_event(&mut session)else{panic!("orphan")};
        session.unlink(root,"root-full",123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
        if linked{session.link(root,"extent-probe",root,"survivor",123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Linked{..}));}
        session.create(root,"source",create_options()).unwrap();let SessionEvent::Created{inode,..}=session_event(&mut session)else{panic!("create")};
        if !retained{session.close(victim).unwrap();}
        session.rename_to(root,"source",root,"extent-probe",123456791,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Renamed{..}));
        session.open_path("/extent-probe").unwrap();let SessionEvent::Opened(file,_)=session_event(&mut session)else{panic!("new file")};assert_eq!(session.metadata(file).unwrap().inode,inode);session.close(file).unwrap();
        session.close(orphan).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==orphan));
        if retained{session.close(victim).unwrap();if !linked{assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==victim));}}
        session.close(root).unwrap();assert!(session.release().is_ok());
        let path=save_image(&state.borrow(),&format!("replace-owned-{retained}-{linked}"));let check=std::process::Command::new("e2fsck").args(["-fn"]).arg(path).output().unwrap();assert!(check.status.success(),"{check:?}");
    }}
}

#[test]
fn checked_rename_authorizes_both_parents_and_sticky_entries_without_following_links(){
    use aluminos_ext4::{ReadSession,SessionEvent,OpenAccess,owner::{Owner,Request}};
    // Directory modes, caller, source/victim ownership, destination presence.
    for (sm,dm,uid,suid,duid,present,expected) in [
        (0o1777,0o1777,2000,2000,2000,true,None),
        (0o1777,0o1777,2000,3000,2000,true,Some(Error::Denied)),
        (0o1777,0o1777,2000,2000,3000,true,Some(Error::Denied)),
        (0o1777,0o1777,0,2000,2000,true,Some(Error::Denied)),
        (0o1777,0o1777,1000,3000,1000,true,None),
        (0o1777,0o1777,1000,3000,3000,true,Some(Error::Denied)),
        (0o1777,0o1777,2000,2000,3000,false,None),
        (0o777,0o777,2000,3000,3000,true,None),
        (0o755,0o777,2000,2000,2000,true,Some(Error::Denied)),
        (0o777,0o755,2000,2000,2000,true,Some(Error::Denied)),
        (0o666,0o777,2000,2000,2000,true,Some(Error::Denied)),
        (0o777,0o666,2000,2000,2000,true,Some(Error::Denied)),
    ]{
        let (disk,state)=setup();let disk=clean_disk(disk);
        for (path,number,mode,owner_uid) in [("/",2,sm,1000u16),("/lost+found",11,dm,1100u16)]{
            patch_named_inode(&state,path,number,|raw|{raw[..2].copy_from_slice(&(0x4000u16|mode).to_le_bytes());raw[2..4].copy_from_slice(&owner_uid.to_le_bytes());raw[24..26].copy_from_slice(&1000u16.to_le_bytes());raw[120..124].fill(0);});
        }
        let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        session.open_directory("/lost+found").unwrap();let SessionEvent::Opened(dir,_)=session_event(&mut session)else{panic!("dir")};
        let mut options=create_options();options.uid=suid;session.symlink(root,"source",b"missing-source-target",options).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        if present{options.uid=duid;session.symlink(dir,"destination",b"../extent-probe",options).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));}
        let writes=state.borrow().writes;let mut owner=Owner::new(session).ok().unwrap();
        let request=owner.submit(Request::RenameChecked{source:root,old:"source".into(),destination:dir,new:"destination".into(),seconds:123456790,nanos:0,access:OpenAccess{uid,gid:4000,requested:0}}).ok().unwrap();
        for _ in 0..10000{if owner.poll(){break}}
        let (id,result)=owner.take().unwrap();assert_eq!(id,request);
        if let Some(error)=expected{assert!(matches!(result,Err(e) if e==error));assert_eq!(state.borrow().writes,writes);}else{assert!(matches!(result,Ok(SessionEvent::Renamed{directory}) if directory==root));}
        assert!(!owner.failed());assert_eq!(owner.reserved_payload(),0);let mut session=owner.into_session().ok().unwrap();
        if expected.is_none(){session.readlink(dir,"destination").unwrap();assert!(matches!(session_event(&mut session),SessionEvent::ReadLink(b) if b==b"missing-source-target"));}
        session.read_at(file,0,4).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(b) if b==b"RRRR"));
        for id in [file,root,dir]{session.close(id).unwrap();}assert!(session.release().is_ok());
    }
}

#[test]
fn checked_rename_holds_fifo_and_payload_until_both_lookups_and_commit_finish(){
    use aluminos_ext4::{ReadSession,SessionEvent,OpenAccess,owner::{Owner,Request}};
    let (disk,_)=setup();let (session,file)=ReadSession::from_handle(open_file(clean_disk(disk))).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    session.create(root,"source",create_options()).unwrap();let SessionEvent::Created{inode,..}=session_event(&mut session)else{panic!("create")};
    let uid=session.metadata(root).unwrap().uid;let gid=session.metadata(root).unwrap().gid;let access=OpenAccess{uid,gid,requested:0};
    let mut owner=Owner::new(session).ok().unwrap();let mut old=String::with_capacity(64);old.push_str("source");let mut new=String::with_capacity(128);new.push_str("extent-probe");let charged=old.capacity()+new.capacity();
    let first=owner.submit(Request::RenameChecked{source:root,old,destination:root,new,seconds:123456790,nanos:0,access}).ok().unwrap();
    let second=owner.submit(Request::RelativeMetadataChecked{parent:root,path:"extent-probe".into(),follow:false,access}).ok().unwrap();
    for _ in 0..10000{assert!(owner.reserved_payload()>=charged);if owner.poll(){break}}
    let (id,result)=owner.take().unwrap();assert_eq!(id,first);assert!(matches!(result,Ok(SessionEvent::Renamed{..})));
    for _ in 0..10000{if owner.poll(){break}}
    let (id,result)=owner.take().unwrap();assert_eq!(id,second);assert!(matches!(result,Ok(SessionEvent::Metadata(m)) if m.inode==inode));assert_eq!(owner.reserved_payload(),0);
    // Missing source must not be confused with a missing destination and must
    // leave the owner usable for the next request.
    owner.submit(Request::RenameChecked{source:root,old:"missing".into(),destination:root,new:"extent-probe".into(),seconds:123456791,nanos:0,access}).ok().unwrap();
    for _ in 0..10000{if owner.poll(){break}}assert!(matches!(owner.take().unwrap().1,Err(Error::NotFound)));assert!(!owner.failed());
    let mut session=owner.into_session().ok().unwrap();session.close(file).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==file));session.close(root).unwrap();assert!(session.release().is_ok());
}

#[test]
fn same_inode_rename_succeeds_without_io_or_metadata_changes(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for dirty in [false,true]{
        let (disk,state)=setup();let (session,file)=ReadSession::from_handle(open_file(clean_disk(disk))).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        session.open_directory("/lost+found").unwrap();let SessionEvent::Opened(dir,_)=session_event(&mut session)else{panic!("dir")};
        session.link(root,"extent-probe",dir,"alias",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Linked{..}));
        let orphan=if dirty{
            session.open_path("/root-full").unwrap();let SessionEvent::Opened(orphan,_)=session_event(&mut session)else{panic!("orphan")};
            session.unlink(root,"root-full",123456790,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));Some(orphan)
        }else{None};
        let before=state.borrow().stable.clone();let writes=state.borrow().writes;let flushes=state.borrow().flushes;let metadata=session.metadata(file).unwrap();
        for (source,old,destination,new) in [(root,"extent-probe",root,"extent-probe"),(root,"extent-probe",dir,"alias"),(root,"lost+found",root,"lost+found")]{
            session.rename_to(source,old,destination,new,123456791,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Renamed{directory} if directory==source));
            assert_eq!(state.borrow().stable,before);assert_eq!(state.borrow().writes,writes);assert_eq!(state.borrow().flushes,flushes);assert_eq!(session.metadata(file).unwrap(),metadata);
        }
        // The no-op must return ownership of an existing journal lease too.
        session.overwrite_at(file,0,b"after-noop",123456792,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));
        if let Some(orphan)=orphan{session.close(orphan).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Closed(id) if id==orphan));}
        for id in [file,root,dir]{session.close(id).unwrap();}assert!(session.release().is_ok());
        assert_eq!(directory_name_at(state.borrow().stable.clone(),11,b"alias"),Ok(12));
        let path=save_image(&state.borrow(),&format!("rename-same-inode-{dirty}"));let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{check:?}");
    }
}

#[test]
fn owner_directory_path_tracks_reparenting_and_retains_fifo_without_writes(){
    use aluminos_ext4::{ReadSession,SessionEvent,Error,owner::{Owner,Request}};
    fn call(owner:&mut Owner<Disk>,request:Request)->Result<SessionEvent,Error>{
        let id=owner.submit(request).ok().unwrap();
        for _ in 0..100000{if owner.poll(){let (done,result)=owner.take().unwrap();assert_eq!(done,id);return result}}
        panic!("directory path did not complete")
    }
    let (disk,state)=setup();let (session,regular)=ReadSession::from_handle(open_file(clean_disk(disk))).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    let mut options=create_options();options.mode=0x41c0;
    session.create(root,"parent",options).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
    session.open_directory("/parent").unwrap();let SessionEvent::Opened(parent,_)=session_event(&mut session)else{panic!("parent")};
    session.create(parent,"child",options).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
    session.open_directory("/parent/child").unwrap();let SessionEvent::Opened(child,_)=session_event(&mut session)else{panic!("child")};
    let mut owner=Owner::new(session).ok().unwrap();
    assert!(matches!(call(&mut owner,Request::DirectoryPath(root)),Ok(SessionEvent::Path(p)) if p==b"/"));
    assert!(matches!(call(&mut owner,Request::DirectoryPath(regular)),Err(Error::NotDirectory)));
    let writes=state.borrow().writes;let flushes=state.borrow().flushes;
    for _ in 0..80{assert!(matches!(call(&mut owner,Request::DirectoryPath(child)),Ok(SessionEvent::Path(p)) if p==b"/parent/child"));}
    assert_eq!(state.borrow().writes,writes);assert_eq!(state.borrow().flushes,flushes);
    // Only one free handle: the walk opens its first parent, then exhausts
    // capacity while opening the next. Its temporary descriptor must retire.
    let mut occupied=Vec::new();for _ in 0..4091{
        let Ok(SessionEvent::Opened(file,_))=call(&mut owner,Request::Open{path:"/".into(),kind:aluminos_ext4::OpenKind::Directory,follow:true})else{panic!("fill handles")};occupied.push(file);
    }
    for _ in 0..3{assert!(matches!(call(&mut owner,Request::DirectoryPath(child)),Err(Error::Io(aluminos_block::Error::Resources))));assert!(!owner.failed());}
    for file in occupied{assert!(matches!(call(&mut owner,Request::Close(file)),Ok(SessionEvent::Closed(id)) if id==file));}
    assert!(matches!(call(&mut owner,Request::DirectoryPath(child)),Ok(SessionEvent::Path(p)) if p==b"/parent/child"));
    let first=owner.submit(Request::DirectoryPath(child)).ok().unwrap();
    let rename=owner.submit(Request::RenameNoReplace{source:parent,old:"child".into(),destination:root,new:"moved".into(),seconds:123456790,nanos:0}).ok().unwrap();
    let last=owner.submit(Request::DirectoryPath(child)).ok().unwrap();
    let mut results=Vec::new();for _ in 0..100000{if owner.poll(){results.push(owner.take().unwrap());if results.len()==3{break}}}
    assert_eq!(results.len(),3);assert_eq!(results[0].0,first);assert_eq!(results[1].0,rename);assert_eq!(results[2].0,last);
    assert!(matches!(&results[0].1,Ok(SessionEvent::Path(p)) if p==b"/parent/child"));
    assert!(matches!(&results[1].1,Ok(SessionEvent::Renamed{..})));
    assert!(matches!(&results[2].1,Ok(SessionEvent::Path(p)) if p==b"/moved"));
    assert!(!owner.failed());assert_eq!(owner.reserved_payload(),0);
    let mut session=owner.into_session().ok().unwrap();for id in [regular,root,parent,child]{session.close(id).unwrap();}
    assert!(session.release().is_ok());
}

#[test]
fn chmod_preserves_contents_refreshes_aliases_and_rejects_unauthorized_changes(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_inode(12).unwrap();let SessionEvent::Opened(alias,_)=session_event(&mut session)else{panic!("alias")};
    let before=session.metadata(file).unwrap();let writes=state.borrow().writes;
    assert_eq!(session.chmod(file,before.uid.wrapping_add(1),0o600,300,1),Err(Error::Denied));
    assert_eq!(session.chmod(file,before.uid,0o4755,300,1),Err(Error::Unsupported));
    assert_eq!(state.borrow().writes,writes);assert_eq!(session.metadata(alias).unwrap(),before);
    for mode in [0,0o640,0o755]{
        assert_eq!(lookup_stat(&mut session,"/extent-probe").unwrap(),session.metadata(file).unwrap());
        session.chmod(file,before.uid,mode,300,123).unwrap();
        assert!(matches!(session_event(&mut session),SessionEvent::ModeChanged(id) if id==file));
        let after=session.metadata(alias).unwrap();assert_eq!(after.mode,0x8000|mode);
        assert_eq!(lookup_stat(&mut session,"/extent-probe").unwrap(),after);
        assert_eq!(after.modified,before.modified);assert_eq!(after.size,before.size);assert_eq!(after.sectors,before.sectors);
        assert_eq!(after.changed,aluminos_ext4::Timestamp{seconds:300,nanoseconds:123});
        assert!(state.borrow().volatile.is_empty());
    }
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    let owner=session.metadata(root).unwrap().uid;session.chmod(root,owner,0o750,301,0).unwrap();
    assert!(matches!(session_event(&mut session),SessionEvent::ModeChanged(id) if id==root));
    assert_eq!(session.metadata(root).unwrap().mode,0o40750);
    session.close(root).unwrap();session.close(alias).unwrap();session.close(file).unwrap();assert!(session.release().is_ok());
    let path=save_image(&state.borrow(),"chmod-session");let check=std::process::Command::new("e2fsck").arg("-fn").arg(path).output().unwrap();assert!(check.status.success(),"{:?}",check);
}

#[test]
fn chmod_power_cuts_preserve_acknowledged_mode_and_file_bytes(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for dirty in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);
        let expected=read_named(fresh_stable(state.borrow().stable.clone()),"/lost+found/nested");
        let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        if dirty{session.unlink(root,"extent-probe",123456789,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));}
        session.open_path("/lost+found/nested").unwrap();let SessionEvent::Opened(target,_)=session_event(&mut session)else{panic!("target")};
        let old=session.metadata(target).unwrap();session.chmod(target,old.uid,0o751,123456790,123).unwrap();
        let mut cuts=Vec::new();let mut finished=false;
        for _ in 0..10000{
            let polls=state.borrow().polls;let done=session.poll().unwrap();assert!(state.borrow().polls<=polls+2);
            let ack=matches!(done,Some(SessionEvent::ModeChanged(id)) if id==target);assert!(done.is_none()||ack);
            let s=state.borrow();cuts.push((s.stable.clone(),ack));let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());cuts.push((early,ack));
            if ack{finished=true;break}
        }
        assert!(finished);let new=session.metadata(target).unwrap();
        for (stable,ack) in cuts{
            let clean=stable[&2][96]&4==0;let disk=fresh_stable(stable);
            let disk=if clean{disk}else{clear_orphans(disk)};let handle=open_named(disk,"/lost+found/nested");
            let (session,id)=ReadSession::from_handle(handle).unwrap();let actual=session.metadata(id).unwrap();
            assert!(actual==old||actual==new);if ack{assert_eq!(actual,new)}
            let mut session=session.into_writable().ok().unwrap();
            for (index,chunk) in expected.chunks(65536).enumerate(){
                session.read_at(id,(index*65536) as u64,chunk.len()).unwrap();
                assert!(matches!(session_event(&mut session),SessionEvent::Read(bytes) if bytes==chunk));
            }
        }
        // The open orphan can also change its permissions without clearing its
        // orphan link or losing its extents before the final close.
        if dirty{let uid=session.metadata(file).unwrap().uid;session.chmod(file,uid,0o600,123456791,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::ModeChanged(id) if id==file));}
    }
}

#[test]
fn chmod_io_failure_never_acknowledges_or_reuses_uncertain_session(){
    use aluminos_ext4::ReadSession;
    for read_error in [false,true]{
        let (disk,state)=setup();let disk=clean_disk(disk);let (session,id)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
        lookup_stat(&mut session,"/extent-probe").unwrap();
        let uid=session.metadata(id).unwrap().uid;let writes=state.borrow().writes;
        session.chmod(id,uid,0o600,300,0).unwrap();
        if read_error{state.borrow_mut().fail_read=true}else{state.borrow_mut().fail_flush=true}
        let mut failed=false;for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(_)=>{failed=true;break},Ok(Some(_))=>panic!("failed chmod acknowledged")}}
        assert!(failed);if read_error{assert_eq!(state.borrow().writes,writes)}
        assert_eq!(session.path_metadata("/extent-probe",true),Err(Error::State));
        assert_eq!(session.read_at(id,0,1),Err(Error::State));assert!(session.release().is_err());
    }
}

#[test]
fn chmod_owner_fifo_reports_new_metadata_only_after_durable_completion(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,state)=setup();let (session,file)=ReadSession::from_handle(open_file(clean_disk(disk))).unwrap();let session=session.into_writable().ok().unwrap();
    let uid=session.metadata(file).unwrap().uid;let mut owner=Owner::new(session).ok().unwrap();
    let denied=owner.submit(Request::Chmod{file,uid:uid.wrapping_add(1),mode:0o600,seconds:300,nanos:0}).ok().unwrap();
    let changed=owner.submit(Request::Chmod{file,uid,mode:0o751,seconds:301,nanos:2}).ok().unwrap();
    let stat=owner.submit(Request::Metadata(file)).ok().unwrap();
    let mut results=Vec::new();for _ in 0..10000{if owner.poll(){results.push(owner.take().unwrap());if results.len()==3{break}}}
    assert_eq!(results.len(),3);assert_eq!(results[0].0,denied);assert!(matches!(results[0].1,Err(Error::Denied)));
    assert_eq!(results[1].0,changed);assert!(matches!(results[1].1,Ok(SessionEvent::ModeChanged(id)) if id==file));
    assert_eq!(results[2].0,stat);assert!(matches!(results[2].1,Ok(SessionEvent::Metadata(m)) if m.mode==0o100751));
    assert!(!owner.failed());assert_eq!(owner.reserved_payload(),0);assert!(state.borrow().volatile.is_empty());
    let mut session=owner.into_session().ok().unwrap();session.close(file).unwrap();assert!(session.release().is_ok());
}

fn cached_commit_setup()->(aluminos_ext4::Commit<aluminos_block::cache::Cache<Disk>>,Rc<RefCell<State>>,u64,usize){
    let (disk,state)=setup();let disk=clean_disk(disk);
    let target=*state.borrow().stable.iter().find(|(_,bytes)|bytes==&&vec![b'R';4096]).unwrap().0;
    let base=state.borrow().flushes;
    let cache=aluminos_block::cache::Cache::new(disk,65536).ok().unwrap();
    let mut open=aluminos_ext4::OpenJournal::start(cache).unwrap();let mut writer=None;
    for _ in 0..10000{if let Some(done)=open.poll().unwrap(){writer=Some(done);break}}
    let commit=writer.unwrap().commit(&[aluminos_ext4::journal::JournalBlock{block:target/8,bytes:[b'S';4096]}],200,0).unwrap();
    (commit,state,target,base)
}
#[test]
fn cached_journal_power_cuts_include_software_writeback_commit_and_checkpoint(){
    let (mut commit,state,home,_)=cached_commit_setup();let mut snapshots=Vec::new();
    let mut save=|ack|{
        let s=state.borrow();snapshots.push((s.stable.clone(),ack));
        let mut early=s.stable.clone();merge_writes(&mut early,s.volatile.clone());snapshots.push((early,ack));
    };
    let mut committed=None;
    for _ in 0..1000{let done=commit.poll().unwrap();save(done.is_some());if done.is_some(){committed=done;break}}
    let mut checkpoint=committed.unwrap().checkpoint().unwrap();let mut checkpointed=None;
    for _ in 0..1000{let done=checkpoint.poll().unwrap();save(true);if done.is_some(){checkpointed=done;break}}
    let mut finish=checkpointed.unwrap().finish().unwrap();let mut finished=None;
    for _ in 0..1000{let done=finish.poll().unwrap();save(true);if done.is_some(){finished=done;break}}
    let cache=finished.unwrap().into_device();assert_eq!(cache.dirty_bytes(),0);assert!(cache.into_inner().is_ok());
    let mut durable_cases=0;
    for (stable,ack) in snapshots {
        // Neither software dirty pages nor hardware volatile data survives.
        let clean=stable[&2][96]&4==0;let (disk,s)=setup();s.borrow_mut().stable=stable;
        if clean {read_recovered_first(disk,if ack{b'S'}else{b'R'});if ack{durable_cases+=1;}continue}
        let mut inspect=InspectJournal::start(disk).unwrap();let mut image=None;
        for _ in 0..10000{if let Some(done)=inspect.poll().unwrap(){image=Some(done);break}}
        let mut replay=image.unwrap().plan(8).unwrap().apply().unwrap();let mut replayed=None;
        for _ in 0..1000{if let Some(done)=replay.poll().unwrap(){replayed=Some(done);break}}
        let mut finish=replayed.unwrap().finish().unwrap();let mut recovered=None;
        for _ in 0..1000{if let Some(done)=finish.poll().unwrap(){recovered=Some(done);break}}
        let byte=s.borrow().stable[&home][0];assert!(matches!(byte,b'R'|b'S'));
        if ack{assert_eq!(byte,b'S');durable_cases+=1;}
        read_recovered_first(recovered.unwrap().into_device(),byte);
    }
    assert!(durable_cases>10);
}
#[test]
fn cached_journal_flush_errors_cannot_acknowledge_commit(){
    for barrier in 1..=3{
        let (mut commit,state,home,base)=cached_commit_setup();let mut failed=false;
        for _ in 0..1000{
            if state.borrow().flushes>=base+barrier{state.borrow_mut().fail_flush=true;}
            match commit.poll(){Ok(None)=>{},Ok(Some(_))=>panic!("failed cached barrier acknowledged"),Err(_)=>{failed=true;break}}
        }
        assert!(failed);assert_eq!(state.borrow().stable[&home],vec![b'R';4096]);
    }
}


#[test]
fn parent_resolution_rejects_checksummed_root_redirection_and_self_parent(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    for (path,number,parent) in [("/",2u32,2u32),("/",2,11),("/lost+found",11,2),("/lost+found",11,11)]{
        let (disk,state)=setup();let disk=clean_disk(disk);
        let source=std::env::var_os("ALUMINOS_EXT4_RECOVERY_IMAGE").unwrap();
        let mut generation=[0;4];
        patch_named_inode(&state,path,number,|raw|generation.copy_from_slice(&raw[100..104]));
        let query=std::process::Command::new("debugfs").args(["-R",&format!("bmap {path} 0")]).arg(&source).output().unwrap();
        assert!(query.status.success());let block=String::from_utf8(query.stdout).unwrap().trim().parse::<u64>().unwrap();
        let mut image=File::open(source).unwrap();let mut uuid=[0;16];
        image.seek(SeekFrom::Start(1024+104)).unwrap();image.read_exact(&mut uuid).unwrap();
        let mut bytes=vec![0;4096];image.seek(SeekFrom::Start(block*4096)).unwrap();image.read_exact(&mut bytes).unwrap();
        let up=u16::from_le_bytes(bytes[4..6].try_into().unwrap()) as usize;
        assert_eq!(&bytes[up+8..up+10],b"..");
        bytes[up..up+4].copy_from_slice(&parent.to_le_bytes());
        let seed=crc(crc(crc(!0,&uuid),&number.to_le_bytes()),&generation);
        let checksum=crc(seed,&bytes[..4084]);bytes[4092..4096].copy_from_slice(&checksum.to_le_bytes());
        state.borrow_mut().stable.insert(block*8,bytes);
        let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();
        let mut session=session.into_writable().ok().unwrap();
        session.open_directory(path).unwrap();let SessionEvent::Opened(directory,_)=session_event(&mut session)else{panic!("directory")};
        let writes=state.borrow().writes;let flushes=state.borrow().flushes;
        // Start from an owned directory so resolution must inspect its current
        // on-disk parent rather than use an ancestor already visited in a path.
        session.open_relative(directory,"..",true).unwrap();
        if parent==2{
            let SessionEvent::Opened(up,_)=session_event(&mut session)else{panic!("valid parent rejected")};
            assert_eq!(session.metadata(up).unwrap().inode,2);
            session.close(up).unwrap();session.close(directory).unwrap();session.close(old).unwrap();
            assert!(session.release().is_ok());assert_eq!(state.borrow().writes,writes);assert_eq!(state.borrow().flushes,flushes);
            continue;
        }
        let mut rejected=false;
        for _ in 0..10000{match session.poll(){Ok(None)=>{},Err(Error::Corrupt)=>{rejected=true;break},Err(error)=>panic!("wrong parent error: {error:?}"),Ok(Some(_))=>panic!("invalid parent admitted")}}
        assert!(rejected);assert_eq!(state.borrow().writes,writes);assert_eq!(state.borrow().flushes,flushes);
        // Metadata corruption poisons this mount instead of exposing a partial
        // namespace or allowing a writable owner to resume after the error.
        assert!(session.read_at(old,0,1).is_err());assert!(session.release().is_err());
    }
}

fn contiguous_regular_file()->(Disk,Rc<RefCell<State>>,Vec<u8>) { contiguous_regular_file_size(16384+77) }
fn contiguous_regular_file_size(size:usize)->(Disk,Rc<RefCell<State>>,Vec<u8>) {
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);
    let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();
    let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();
    let SessionEvent::Opened(root,_)=session_event(&mut session) else {panic!("root")};
    session.create(root,"batch-data",create_options()).unwrap();
    assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
    session.open_path("/batch-data").unwrap();
    let SessionEvent::Opened(file,_)=session_event(&mut session) else {panic!("file")};
    let mut expected=vec![0u8;size];
    for (i,b) in expected.iter_mut().enumerate(){*b=(i%251) as u8;}
    for chunk in expected.chunks(65536) {
        session.append(file,chunk,123456790,0).unwrap();
        assert!(matches!(session_event(&mut session),SessionEvent::Written{bytes,..} if bytes==chunk.len()));
    }
    session.close(file).unwrap();
    session.close(root).unwrap();
    session.close(old).unwrap();
    (session.release().ok().unwrap(),state,expected)
}
fn read_complete(file:&mut aluminos_ext4::ReadHandle<Disk>)->Vec<u8> {
    for _ in 0..10000 {if let Some(bytes)=file.poll_read().unwrap(){return bytes.into_vec().unwrap();}}
    panic!("read timeout")
}
#[test]
fn regular_extent_batches_are_bounded_and_fail_closed() {
    let (disk,state,expected)=contiguous_regular_file();
    let mut file=open_named(disk,"/batch-data");
    state.borrow_mut().read_counts.clear();
    assert_eq!(file.read_at(0,16384),Ok(()));
    let first=read_complete(&mut file);
    assert_eq!(first.len(),16384);
    assert_eq!(first.as_slice(),&expected[..16384]);
    assert!(state.borrow().read_counts.iter().any(|&sectors|sectors>8));
    assert!(state.borrow().read_counts.iter().all(|&sectors|sectors<=128));
    assert_eq!(file.read_at(137,6000),Ok(()));
    let unaligned=read_complete(&mut file);
    assert_eq!(unaligned.len(),6000);
    assert_eq!(unaligned.as_slice(),&expected[137..6137]);
    assert_eq!(file.read_at(16370,100),Ok(()));
    let tail=read_complete(&mut file);
    assert_eq!(tail.len(),91);
    assert_eq!(tail.as_slice(),&expected[16370..]);
    for offset in [expected.len() as u64,expected.len() as u64+4096] {
        assert_eq!(file.read_at(offset,4096),Ok(()));
        assert!(read_complete(&mut file).is_empty());
    }
    assert_eq!(file.read_at(0,aluminos_ext4::MAX_READ_BYTES+1),Err(Error::Unsupported));
    assert_eq!(file.read_at(0,16384),Ok(()));
    state.borrow_mut().fail_read=true;
    let mut failed=false;
    for _ in 0..10000 {match file.poll_read(){Ok(None)=>{},Err(Error::Io(_))=>{failed=true;break},Err(error)=>panic!("unexpected read error: {error:?}"),Ok(Some(bytes))=>panic!("unexpected {} bytes",bytes.len())}}
    assert!(failed);
    assert_eq!(file.read_at(0,1),Err(Error::State));
}

#[test]
fn regular_extent_rejects_malformed_batched_completion() {
    for wrong_identity in [true,false] {
        let (disk,state,_)=contiguous_regular_file();
        let mut file=open_named(disk,"/batch-data");
        {let mut s=state.borrow_mut();s.bad_read_identity=wrong_identity;s.bad_read_length=!wrong_identity;}
        assert_eq!(file.read_at(0,16384),Ok(()));
        let mut failed=false;
        for _ in 0..10000 {match file.poll_read(){Ok(None)=>{},Err(Error::Corrupt)=>{failed=true;break},Err(error)=>panic!("unexpected read error: {error:?}"),Ok(Some(bytes))=>panic!("unexpected {} bytes",bytes.len())}}
        assert!(failed);
        assert_eq!(file.read_at(0,1),Err(Error::State));
    }
}

#[test]
fn checked_open_returns_authorized_metadata_snapshot() {
    use aluminos_ext4::{ReadSession,SessionEvent,OpenAccess,OpenKind,owner::{Owner,Request}};
    let (disk,state)=setup();let disk=clean_disk(disk);
    patch_named_inode(&state,"/",2,|raw|{raw[..2].copy_from_slice(&0x41edu16.to_le_bytes());});
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();
    let mut owner=Owner::new(session.into_writable().ok().unwrap()).ok().unwrap();
    owner.submit(Request::OpenChecked{path:"/".into(),kind:OpenKind::Directory,follow:true,access:OpenAccess{uid:0,gid:0,requested:1}}).ok().unwrap();
    for _ in 0..10000 {if owner.poll(){break}}
    let Ok(SessionEvent::Opened(root,opened))=owner.take().unwrap().1 else{panic!("checked open")};
    assert_eq!(opened.inode,2);assert_eq!(opened.mode,0x41ed);
    let mut session=owner.into_session().ok().unwrap();
    assert_eq!(opened,session.metadata(root).unwrap());
    session.chmod(root,0,0o700,123456790,0).unwrap();
    assert!(matches!(session_event(&mut session),SessionEvent::ModeChanged(id) if id==root));
    assert_eq!(opened.mode,0x41ed);assert_eq!(session.metadata(root).unwrap().mode,0x41c0);
    session.close(root).unwrap();session.close(file).unwrap();assert!(session.release().is_ok());
}

#[test]
fn owner_admission_polls_ready_read_in_same_turn() {
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,_)=setup();let disk=clean_disk(disk);
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();
    let mut owner=Owner::new(session.into_writable().ok().unwrap()).ok().unwrap();
    owner.submit(Request::Read{file,offset:0,length:0}).ok().unwrap();
    assert!(owner.poll());
    assert!(matches!(owner.take().unwrap().1,Ok(SessionEvent::Read(bytes)) if bytes.is_empty()));
}

#[test]
fn large_read_request_preserves_device_bounds_and_unaligned_eof() {
    for large_transfers in [false,true] {
    let (disk,state,expected)=contiguous_regular_file_size(aluminos_ext4::MAX_READ_BYTES+8192+77);
    state.borrow_mut().large_transfers=large_transfers;
    let mut file=open_named(disk,"/batch-data");
    for offset in [0usize,137,65535] {
        state.borrow_mut().read_counts.clear();
        file.read_at(offset as u64,aluminos_ext4::MAX_READ_BYTES).unwrap();
        let bytes=read_complete(&mut file);
        assert_eq!(bytes,expected[offset..expected.len().min(offset+aluminos_ext4::MAX_READ_BYTES)]);
        let state=state.borrow();
        if !large_transfers{assert!(state.read_counts.len()>1);}
        else{assert!(state.read_counts.iter().any(|&sectors|sectors>128));}
        assert!(state.read_counts.iter().all(|&sectors|sectors<=if large_transfers{2048}else{128}));
    }
    }
}

#[test]
fn owner_parallel_reads_complete_out_of_order_and_mutations_are_barriers(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    for single_handle in [false,true]{
    let (disk,state,expected)=contiguous_regular_file_size(16384);
    let (session,first)=ReadSession::from_handle(open_named(disk,"/batch-data")).unwrap();
    let mut session=session.into_writable().ok().unwrap();let mut files=vec![first];
    for _ in 1..4 {session.open_path("/batch-data").unwrap();let SessionEvent::Opened(file,_)=session_event(&mut session)else{panic!()};files.push(file);}
    state.borrow_mut().peak_reads=0;
    let mut owner=Owner::new(session).ok().unwrap();let mut tickets=Vec::new();
    for (i,&file) in files.iter().enumerate(){let file=if single_handle{first}else{file};tickets.push(owner.submit(Request::Read{file,offset:i as u64*4096,length:4096}).ok().unwrap());}
    let write=owner.submit(Request::Write{file:first,offset:Some(0),bytes:b"changed".to_vec(),seconds:123456790,nanos:0}).ok().unwrap();
    let after=owner.submit(Request::Read{file:files[1],offset:0,length:7}).ok().unwrap();
    let mut order=Vec::new();
    for _ in 0..10000{
        owner.poll();while let Some((id,result))=owner.take(){
            if let Some(index)=tickets.iter().position(|t|*t==id){let SessionEvent::Read(bytes)=result.unwrap()else{panic!()};assert_eq!(bytes,&expected[index*4096..(index+1)*4096]);}
            else if id==write {assert_eq!(order.len(),4);assert!(matches!(result,Ok(SessionEvent::Written{bytes:7,..})));}
            else {assert_eq!(id,after);assert_eq!(order.len(),5);assert!(matches!(result,Ok(SessionEvent::Read(bytes)) if bytes==b"changed"));}
            order.push(id);
        }
        if order.len()==6{break}
    }
    assert_eq!(order.len(),6);assert_ne!(order[0],tickets[0]);assert_eq!(state.borrow().peak_reads,4);assert_eq!(owner.read_stats().peak_active,4);assert_eq!(owner.read_stats().started,5);
    for _ in 0..10000{if !owner.has_background_reads(){break}assert!(!owner.poll());}
    assert!(!owner.has_background_reads());
    let mut session=owner.into_session().ok().unwrap();for file in files{session.close(file).unwrap();}assert!(session.release().is_ok());
}
}

// Return after the demand reply, while its speculative successor still belongs
// to the owner. Tests below must drive that work without another client read.
fn owner_with_pending_readahead()->(aluminos_ext4::owner::Owner<Disk>,aluminos_ext4::FileId,Rc<RefCell<State>>,Vec<u8>){
    owner_with_pending_readahead_orphan(false)
}

#[test]
fn readahead_completed_window_survives_reopen_but_not_mutation(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    for mutate in [false,true] {
        let (disk,state,expected)=contiguous_regular_file_size(128*1024);
        let (session,file)=ReadSession::from_handle(open_named(disk,"/batch-data")).unwrap();
        let mut owner=Owner::new(session.into_writable().ok().unwrap()).ok().unwrap();
        owner.submit(Request::Read{file,offset:0,length:4096}).ok().unwrap();
        let mut replied=false;
        for _ in 0..10000 {
            owner.poll();
            if let Some((_,result))=owner.take(){
                assert!(!replied);replied=true;
                assert!(matches!(result,Ok(SessionEvent::Read(bytes)) if bytes==expected[..4096]));
            }
            if replied&&!owner.has_background_reads(){break}
        }
        assert!(replied);assert!(!owner.has_background_reads());
        let mut session=owner.into_session().ok().unwrap();
        if mutate {
            let uid=session.metadata(file).unwrap().uid;
            session.chmod(file,uid,0o600,123456791,0).unwrap();
            assert!(matches!(session_event(&mut session),SessionEvent::ModeChanged(_)));
        }
        session.close(file).unwrap();session.open_path("/batch-data").unwrap();
        let SessionEvent::Opened(file,_)=session_event(&mut session)else{panic!("reopen")};
        let mut owner=Owner::new(session).ok().unwrap();
        state.borrow_mut().read_counts.clear();
        owner.submit(Request::Read{file,offset:4096,length:4096}).ok().unwrap();
        let mut replied=false;
        for _ in 0..10000 {
            owner.poll();
            if let Some((_,result))=owner.take(){
                assert!(matches!(result,Ok(SessionEvent::Read(bytes)) if bytes==expected[4096..8192]));
                replied=true;break
            }
        }
        assert!(replied);
        for _ in 0..10000 {if !owner.has_background_reads(){break}assert!(!owner.poll());assert!(owner.take().is_none());}
        assert!(!owner.has_background_reads());assert!(!owner.failed());
        assert_eq!(state.borrow().read_counts.contains(&128),!mutate,"only completed, uninvalidated inode history can extend a reopened stream");
        let mut session=owner.into_session().ok().unwrap();session.close(file).unwrap();assert!(session.release().is_ok());
    }
}
fn owner_with_pending_readahead_orphan(orphan:bool)->(aluminos_ext4::owner::Owner<Disk>,aluminos_ext4::FileId,Rc<RefCell<State>>,Vec<u8>){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,state,expected)=contiguous_regular_file_size(16384);
    let (session,file)=ReadSession::from_handle(open_named(disk,"/batch-data")).unwrap();
    let mut session=session.into_writable().ok().unwrap();
    if orphan{
        session.open_directory("/").unwrap();
        let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
        session.unlink(root,"batch-data",123456791,0).unwrap();
        assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));
        session.close(root).unwrap();
    }
    // Keep the successor queued until the demand reply for lifecycle tests.
    state.borrow_mut().read_depth=1;
    let mut owner=Owner::new(session).ok().unwrap();
    let ticket=owner.submit(Request::Read{file,offset:0,length:4096}).ok().unwrap();
    for _ in 0..10000{
        owner.poll();
        if let Some((id,result))=owner.take(){
            assert_eq!(id,ticket);
            assert!(matches!(result,Ok(SessionEvent::Read(bytes)) if bytes==expected[..4096]));
            assert!(owner.has_background_reads());
            assert_eq!(owner.outstanding(),0);
            assert_eq!(owner.reserved_payload(),0);
            return (owner,file,state,expected)
        }
    }
    panic!("demand read did not complete")
}

#[test]
fn owner_readahead_progresses_after_last_demand_reply_without_client_requests(){
    let (mut owner,file,state,_)=owner_with_pending_readahead();
    let before=state.borrow().read_completions;
    for _ in 0..10000{
        assert!(!owner.poll(),"speculation must not publish a client reply");
        assert!(owner.take().is_none());
        if !owner.has_background_reads(){break}
    }
    assert!(!owner.has_background_reads(),"idle owner must finish speculative IO");
    assert!(state.borrow().read_completions>before,"background work must reach the device");
    assert!(!owner.failed());
    let mut session=owner.into_session().ok().unwrap();
    session.close(file).unwrap();assert!(session.release().is_ok());
}

#[test]
fn readahead_is_not_cancelled_by_open_or_metadata(){
    use aluminos_ext4::{SessionEvent,OpenKind,owner::Request};
    for open in [false,true] {
        let (mut owner,file,state,_)=owner_with_pending_readahead();
        let before=state.borrow().read_completions;
        let request=if open {Request::Open{path:"/batch-data".into(),kind:OpenKind::Regular,follow:true}}
                    else {Request::Metadata(file)};
        owner.submit(request).ok().unwrap();
        let mut completed=false;let mut second=None;
        for _ in 0..10000 {
            owner.poll();
            if let Some((_,result))=owner.take(){
                match result.unwrap(){SessionEvent::Opened(id,_)=>second=Some(id),SessionEvent::Metadata(_)=>{},_=>panic!("read-only response")}
                completed=true;break
            }
        }
        assert!(completed);
        for _ in 0..10000 {
            if !owner.has_background_reads(){break}
            assert!(!owner.poll());
        }
        assert!(state.borrow().read_completions>before,"read-only request cancelled unsent read-ahead");
        assert!(!owner.has_background_reads());assert!(!owner.failed());
        let mut session=owner.into_session().ok().unwrap();session.close(file).unwrap();
        if let Some(id)=second{session.close(id).unwrap();}
        assert!(session.release().is_ok());
    }
}

#[test]
fn owner_readahead_survives_ordinary_close_but_mutations_cancel_and_drain(){
    use aluminos_ext4::{SessionEvent,owner::Request};
    for submitted in [false,true]{for mutate in [false,true]{
        let (mut owner,file,state,_)=owner_with_pending_readahead();
        if submitted{
            state.borrow_mut().hold_reads=true;
            let before=state.borrow().read_counts.len();
            for _ in 0..100{
                assert!(!owner.poll());
                if state.borrow().read_counts.len()>before{break}
            }
            assert!(state.borrow().read_counts.len()>before,"background request submitted");
        }
        let request=if mutate{Request::Write{file,offset:Some(4096),bytes:b"fresh".to_vec(),seconds:123456791,nanos:0}}else{Request::Close(file)};
        let ticket=owner.submit(request).ok().unwrap();
        if !mutate{assert_eq!(owner.prepare_progress(),Ok(aluminos_ext4::ProgressState::Ready),"detached close is software work even while IO is pending");}
        let reads=state.borrow().read_counts.len();let writes=state.borrow().writes;
        if submitted&&mutate{
            for _ in 0..8{assert!(!owner.poll());assert!(owner.take().is_none());}
            assert!(owner.has_background_reads(),"submitted IO remains owned until completion");
            assert_eq!(state.borrow().writes,writes,"mutation cannot overtake retained IO");
            state.borrow_mut().hold_reads=false;
        }
        let mut done=false;
        for _ in 0..10000{
            owner.poll();
            if let Some((id,result))=owner.take(){
                assert_eq!(id,ticket);
                if mutate{assert!(matches!(result,Ok(SessionEvent::Written{bytes:5,..})));}
                else{assert!(matches!(result,Ok(SessionEvent::Closed(id)) if id==file));}
                done=true;break
            }
        }
        assert!(done);assert!(!owner.failed());
        if mutate{assert!(!owner.has_background_reads());}
        else{
            assert!(owner.has_background_reads(),"ordinary close must leave detached speculation alive");
            assert_eq!(state.borrow().read_counts.len(),reads,"close must not force premature submission");
            assert_eq!(state.borrow().writes,writes);
            assert_eq!(owner.outstanding(),0);
            let completions=state.borrow().read_completions;
            state.borrow_mut().hold_reads=false;
            for _ in 0..10000{
                assert!(!owner.poll());assert!(owner.take().is_none());
                if !owner.has_background_reads(){break}
            }
            assert!(!owner.has_background_reads());
            assert!(state.borrow().read_completions>completions,"speculation progresses after its descriptor is gone");
        }
        let mut session=owner.into_session().ok().unwrap();
        if mutate{
            session.read_at(file,4096,5).unwrap();
            assert!(matches!(session_event(&mut session),SessionEvent::Read(bytes) if bytes==b"fresh"));
            session.close(file).unwrap();
        }
        assert!(session.release().is_ok());
    }}
}

#[test]
fn final_orphan_close_still_cancels_and_drains_readahead_before_reclaim(){
    use aluminos_ext4::{SessionEvent,owner::Request};
    for submitted in [false,true]{
        let (mut owner,file,state,_)=owner_with_pending_readahead_orphan(true);
        if submitted{
            state.borrow_mut().hold_reads=true;
            let before=state.borrow().read_counts.len();
            for _ in 0..100{assert!(!owner.poll());if state.borrow().read_counts.len()>before{break}}
            assert!(state.borrow().read_counts.len()>before);
        }
        let ticket=owner.submit(Request::Close(file)).ok().unwrap();
        if submitted{
            let writes=state.borrow().writes;
            for _ in 0..8{assert!(!owner.poll());assert!(owner.take().is_none());}
            assert!(owner.has_background_reads());
            assert_eq!(state.borrow().writes,writes,"reclaim cannot overtake detached DMA");
            state.borrow_mut().hold_reads=false;
        }
        let mut done=false;
        for _ in 0..10000{
            owner.poll();
            if let Some((id,result))=owner.take(){
                assert_eq!(id,ticket);assert!(matches!(result,Ok(SessionEvent::Closed(id)) if id==file));
                done=true;break
            }
        }
        assert!(done);assert!(!owner.has_background_reads());assert!(!owner.failed());
        assert!(owner.into_session().ok().unwrap().release().is_ok());
    }
}

#[test]
fn demand_overlapping_pending_readahead_arms_device_wait_instead_of_spinning(){
    use aluminos_ext4::{ProgressState,SessionEvent,owner::Request};
    let (mut owner,file,state,expected)=owner_with_pending_readahead();
    state.borrow_mut().hold_reads=true;
    let before=state.borrow().read_counts.len();
    for _ in 0..100{
        assert!(!owner.poll());
        if state.borrow().read_counts.len()>before{break}
    }
    assert_eq!(state.borrow().read_counts.len(),before+1,"speculative read submitted");
    let ticket=owner.submit(Request::Read{file,offset:4096,length:4096}).ok().unwrap();
    // Admission creates software work until the extent walker has prepared its
    // request. Once that request is blocked by speculation, only IO can help.
    assert!(!owner.poll());
    let reads=state.borrow().read_counts.len();let arms=state.borrow().wait_arms;
    for _ in 0..4{
        assert_eq!(owner.prepare_progress(),Ok(ProgressState::Pending));
        assert!(!owner.poll());assert!(owner.take().is_none());
    }
    assert_eq!(state.borrow().read_counts.len(),reads,"overlapping demand stays unsent");
    assert_eq!(state.borrow().wait_arms,arms+4,"each pending classification arms transport");
    state.borrow_mut().hold_reads=false;
    let mut done=false;
    for _ in 0..10000{
        owner.poll();
        if let Some((id,result))=owner.take(){
            assert_eq!(id,ticket);
            assert!(matches!(result,Ok(SessionEvent::Read(bytes)) if bytes==expected[4096..8192]));
            assert!(!done);done=true;
        }
        if done&&!owner.has_background_reads(){break}
    }
    assert!(done);assert!(!owner.has_background_reads());assert!(!owner.failed());
    let mut session=owner.into_session().ok().unwrap();session.close(file).unwrap();assert!(session.release().is_ok());
}

#[test]
fn owner_background_read_failure_retains_device_without_duplicate_demand_reply(){
    use aluminos_ext4::owner::Request;
    let (mut owner,file,state,_)=owner_with_pending_readahead();
    state.borrow_mut().fail_read=true;
    for _ in 0..10000{owner.poll();if owner.failed(){break}}
    assert!(owner.failed());assert!(owner.take().is_none(),"completed demand cannot be failed again");
    assert!(owner.has_background_reads(),"failed transport ownership must remain quarantined");
    let polls=state.borrow().polls;
    for _ in 0..8{assert!(!owner.poll());}
    assert_eq!(state.borrow().polls,polls,"failed device cannot be polled or reused");
    assert!(matches!(owner.submit(Request::Close(file)),Err((Error::State,_))));
    assert!(owner.into_session().is_err());
}

#[test]
fn queued_demand_is_submitted_before_unsent_readahead(){
    use aluminos_ext4::{SessionEvent,owner::Request};
    let (mut owner,file,state,expected)=owner_with_pending_readahead();
    state.borrow_mut().hold_reads=true;
    let before=state.borrow().read_counts.len();
    let ticket=owner.submit(Request::Read{file,offset:8192,length:8192}).ok().unwrap();
    assert!(!owner.poll());
    assert_eq!(state.borrow().read_counts.len(),before+1,"only demand may submit while demand is waiting for admission");
    assert_eq!(state.borrow().read_counts.last(),Some(&16),"the admitted request must be the 8 KiB demand, not 4 KiB speculation");
    state.borrow_mut().hold_reads=false;
    let mut done=false;
    for _ in 0..10000{
        owner.poll();
        if let Some((id,result))=owner.take(){
            assert_eq!(id,ticket);assert!(matches!(result,Ok(SessionEvent::Read(bytes)) if bytes==expected[8192..]));done=true;
        }
        if done&&!owner.has_background_reads(){break}
    }
    assert!(done);assert!(!owner.has_background_reads());assert!(owner.take().is_none());
    let mut session=owner.into_session().ok().unwrap();session.close(file).unwrap();assert!(session.release().is_ok());
}

#[test]
fn parallel_read_failure_keeps_device_quarantined_and_fails_queued_close(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,state,_)=contiguous_regular_file_size(16384);
    let (session,first)=ReadSession::from_handle(open_named(disk,"/batch-data")).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_path("/batch-data").unwrap();let SessionEvent::Opened(second,_)=session_event(&mut session)else{panic!()};
    let mut owner=Owner::new(session).ok().unwrap();state.borrow_mut().fail_read=true;
    for (file,offset) in [(first,0),(second,4096)]{owner.submit(Request::Read{file,offset,length:4096}).ok().unwrap();}
    owner.submit(Request::Close(first)).ok().unwrap();let mut completed=0;
    for _ in 0..100 {owner.poll();while let Some((_,result))=owner.take(){assert!(result.is_err());completed+=1;}if completed==3{break}}
    assert_eq!(completed,3);assert!(owner.failed());assert!(owner.into_session().is_err());
}

#[test]
fn read_lane_limit_alias_overlap_and_close_preserve_admission_order(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,state,expected)=contiguous_regular_file_size(16384);
    let count = aluminos_ext4::MAX_PARALLEL_READS + 2;
    let (session,first)=ReadSession::from_handle(open_named(disk,"/batch-data")).unwrap();let mut session=session.into_writable().ok().unwrap();let mut files=vec![first];
    for _ in 1..count {session.open_path("/batch-data").unwrap();let SessionEvent::Opened(file,_)=session_event(&mut session)else{panic!()};files.push(file);}
    let mut owner=Owner::new(session).ok().unwrap();state.borrow_mut().peak_reads=0;
    let mut requests=Vec::new();
    for &file in &files{requests.push(owner.submit(Request::Read{file,offset:0,length:4096}).ok().unwrap());}
    let closed=owner.submit(Request::Close(first)).ok().unwrap();
    let stale=owner.submit(Request::Read{file:first,offset:0,length:1}).ok().unwrap();
    let eof=owner.submit(Request::Read{file:files[1],offset:16384,length:4096}).ok().unwrap();
    let mut finished=Vec::new();
    for _ in 0..10000{owner.poll();while let Some((id,result))=owner.take(){
        if requests.contains(&id){assert!(!finished.contains(&id));assert!(matches!(result,Ok(SessionEvent::Read(bytes)) if bytes==expected[..4096]));}
        else if id==closed {assert_eq!(finished.len(),count);assert!(matches!(result,Ok(SessionEvent::Closed(f)) if f==first));}
        else if id==stale {assert!(matches!(result,Err(Error::State)));}
        else {assert_eq!(id,eof);assert!(matches!(result,Ok(SessionEvent::Read(bytes)) if bytes.is_empty()));}
        finished.push(id);
    }if finished.len()==count+3{break}}
    assert_eq!(finished.len(),count+3);assert_eq!(owner.read_stats().peak_active,aluminos_ext4::MAX_PARALLEL_READS);assert_eq!(state.borrow().peak_reads,1);
    assert_eq!(owner.outstanding(),0);
    for _ in 0..10000{
        if !owner.has_background_reads(){break}
        assert!(!owner.poll(),"detached speculation cannot publish another client result");
        assert!(owner.take().is_none());
    }
    assert!(!owner.has_background_reads(),"detached speculation must retire before extraction");
    assert!(!owner.failed());assert_eq!(owner.outstanding(),0);
    let mut session=owner.into_session().ok().unwrap();for &file in &files[1..]{session.close(file).unwrap();}assert!(session.release().is_ok());
}

#[test]
fn parallel_final_completion_is_returned_in_the_device_completion_turn(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,state,expected)=contiguous_regular_file_size(8192);
    let (session,file)=ReadSession::from_handle(open_named(disk,"/batch-data")).unwrap();
    let mut owner=Owner::new(session.into_writable().ok().unwrap()).ok().unwrap();
    owner.submit(Request::Read{file,offset:0,length:4096}).ok().unwrap();
    // Disk may finish speculative readahead first. Identify the demanded
    // block by the contents written to the fixture before the read.
    state.borrow_mut().watch_read = Some(expected[..4096].to_vec());
    for _ in 0..20 {
        let polls=state.borrow().polls;
        let ready=owner.poll();
        assert!(state.borrow().polls<=polls+1,"one transport poll per owner turn");
        if state.borrow().watched_read_completed {
            assert!(ready,"ready bytes must not wait for another scheduler turn");
            let SessionEvent::Read(bytes)=owner.take().unwrap().1.unwrap()else{panic!("read response")};
            assert_eq!(bytes,&expected[..4096]);
            // The response is immediate even though speculative ownership
            // still needs independent scheduler turns before extraction.
            for _ in 0..10000{if !owner.has_background_reads(){break}assert!(!owner.poll());}
            assert!(!owner.has_background_reads());assert!(owner.take().is_none());
            let mut session=owner.into_session().ok().unwrap();session.close(file).unwrap();
            assert!(session.release().is_ok());return
        }
    }
    panic!("device never completed")
}


// Resolve through the public session interface so these checks exercise real
// directory blocks and inode decoding, including cached absence.
fn lookup_stat(session:&mut aluminos_ext4::WriteSession<Disk>,path:&str)->Result<aluminos_ext4::Metadata,Error>{
    session.path_metadata(path,true)?;
    for _ in 0..10000{match session.poll(){Ok(None)=>{},Ok(Some(aluminos_ext4::SessionEvent::Metadata(stat)))=>return Ok(stat),Err(e)=>return Err(e),_=>panic!("unexpected lookup event")}}
    panic!("lookup did not complete")
}

#[test]
fn warm_lookup_reduces_io_and_tracks_create_unlink_recreate(){
    use aluminos_ext4::{ReadSession,SessionEvent};
    let (disk,state)=setup();let disk=clean_disk(disk);let (session,old)=ReadSession::from_handle(open_file(disk)).unwrap();let mut session=session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();let SessionEvent::Opened(root,_)=session_event(&mut session)else{panic!("root")};
    for path in ["/lost+found/nested","/cache-new"]{
        let before=state.borrow().read_counts.len();let cold=lookup_stat(&mut session,path);let cold_reads=state.borrow().read_counts.len()-before;
        let before=state.borrow().read_counts.len();assert_eq!(lookup_stat(&mut session,path),cold);let warm_reads=state.borrow().read_counts.len()-before;
        assert!(warm_reads<cold_reads,"{path}: cold={cold_reads}, warm={warm_reads}");
        assert_eq!(warm_reads,0,"warm owned lookup reuses admitted mount authority");
    }
    for round in 0..2{
        session.create(root,"cache-new",create_options()).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Created{..}));
        let stat=lookup_stat(&mut session,"/cache-new").unwrap();assert_eq!(stat.size,0);assert_eq!(lookup_stat(&mut session,"/cache-new").unwrap(),stat);
        session.open_path("/cache-new").unwrap();let SessionEvent::Opened(file,_)=session_event(&mut session)else{panic!("file")};
        session.append(file,b"cached content",300,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Written{..}));assert_eq!(lookup_stat(&mut session,"/cache-new").unwrap().size,14);
        session.truncate(file,3,301,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Truncated{..}));assert_eq!(lookup_stat(&mut session,"/cache-new").unwrap().size,3);
        session.unlink(root,"cache-new",123456792,0).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Unlinked{..}));assert_eq!(lookup_stat(&mut session,"/cache-new"),Err(Error::NotFound));
        assert_eq!(session.metadata(file).unwrap().links,0);session.read_at(file,0,3).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Read(bytes) if bytes==b"cac"));
        session.close(file).unwrap();assert!(matches!(session_event(&mut session),SessionEvent::Closed(_)));assert_eq!(lookup_stat(&mut session,"/cache-new"),Err(Error::NotFound),"round {round}");
    }
    session.close(root).unwrap();session.close(old).unwrap();assert!(session.release().is_ok());
}


#[test]
fn read_wait_preserves_admitted_read_across_arm_failure_and_completion_race(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,state,expected)=contiguous_regular_file_size(8192);
    let (session,file)=ReadSession::from_handle(open_named(disk,"/batch-data")).unwrap();
    let mut owner=Owner::new(session.into_writable().ok().unwrap()).ok().unwrap();
    let ticket=owner.submit(Request::Read{file,offset:0,length:4096}).ok().unwrap();
    assert_eq!(owner.prepare_read_wait(),Ok(true));
    assert_eq!(state.borrow().wait_arms,0,"queued software work must run");
    state.borrow_mut().hold_reads=true;
    let mut blocked=false;
    for _ in 0..100 {
        assert!(!owner.poll());
        if !owner.prepare_read_wait().unwrap(){blocked=true;break}
    }
    assert!(blocked,"submitted read must arm before parking");
    assert!(state.borrow().wait_arms>0);
    state.borrow_mut().wait_fail=true;
    assert_eq!(owner.prepare_read_wait(),Err(Error::Io(Io::Device)));
    assert_eq!(owner.outstanding(),1,"arm failure retains admitted ownership");
    {let mut s=state.borrow_mut();s.wait_fail=false;s.wait_ready=true;}
    assert_eq!(owner.prepare_read_wait(),Ok(true),"completion racing with arm must recheck ready");
    state.borrow_mut().hold_reads=false;
    for _ in 0..100 {
        if owner.poll(){
            let arms=state.borrow().wait_arms;
            assert_eq!(owner.prepare_read_wait(),Ok(true));
            assert_eq!(state.borrow().wait_arms,arms,"finished result cannot park");
            let (id,result)=owner.take().unwrap();assert_eq!(id,ticket);
            assert!(matches!(result,Ok(SessionEvent::Read(bytes)) if bytes==expected[..4096]));
            assert_eq!(owner.outstanding(),0);return
        }
    }
    panic!("read ownership lost after arm failure")
}

#[test]
fn read_handle_ready_and_cached_steps_do_not_arm_transport(){
    let (disk,state,expected)=contiguous_regular_file_size(8192);
    let mut handle=open_named(disk,"/batch-data");
    for _ in 0..2 {
        handle.read_at(0,4096).unwrap();
        let arms=state.borrow().wait_arms;
        assert_eq!(handle.prepare_read_wait(),Ok(true));
        assert_eq!(state.borrow().wait_arms,arms);
        let mut done=false;
        for _ in 0..100 {if let Some(bytes)=handle.poll_read().unwrap(){assert_eq!(bytes,expected[..4096]);done=true;break}}
        assert!(done);
    }
}

#[test]
fn parallel_ready_lane_prevents_parking_while_another_read_is_pending(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,state,expected)=contiguous_regular_file_size(8192);
    let (session,first)=ReadSession::from_handle(open_named(disk,"/batch-data")).unwrap();
    let mut session=session.into_writable().ok().unwrap();
    session.open_path("/batch-data").unwrap();
    let SessionEvent::Opened(second,_)=session_event(&mut session)else{panic!()};
    let mut owner=Owner::new(session).ok().unwrap();
    let a=owner.submit(Request::Read{file:first,offset:0,length:4096}).ok().unwrap();
    let b=owner.submit(Request::Read{file:second,offset:4096,length:4096}).ok().unwrap();
    state.borrow_mut().hold_reads=true;
    let mut blocked=false;
    for _ in 0..100 {assert!(!owner.poll());if !owner.prepare_read_wait().unwrap(){blocked=true;break}}
    assert!(blocked);assert_eq!(state.borrow().peak_reads,2);
    state.borrow_mut().hold_reads=false;
    for _ in 0..100 {
        if owner.poll(){
            assert_eq!(owner.outstanding(),2);
            let arms=state.borrow().wait_arms;
            assert_eq!(owner.prepare_read_wait(),Ok(true));
            assert_eq!(state.borrow().wait_arms,arms,"ready lane must win over pending lane");
            let (id,result)=owner.take().unwrap();
            let offset=if id==a{0}else{assert_eq!(id,b);4096};
            assert!(matches!(result,Ok(SessionEvent::Read(bytes)) if bytes==expected[offset..offset+4096]));
            for _ in 0..100 {if owner.poll(){let (other,result)=owner.take().unwrap();assert_ne!(id,other);assert!(matches!(result,Ok(SessionEvent::Read(_))));return}}
            panic!("remaining lane did not complete")
        }
    }
    panic!("parallel reads did not complete")
}

#[test]
fn progress_pending_read_is_not_overridden_by_queued_mutation_barrier(){
    use aluminos_ext4::{ProgressState,ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,state,expected)=contiguous_regular_file_size(8192);
    let (session,file)=ReadSession::from_handle(open_named(disk,"/batch-data")).unwrap();
    let mut owner=Owner::new(session.into_writable().ok().unwrap()).ok().unwrap();
    let read=owner.submit(Request::Read{file,offset:0,length:4096}).ok().unwrap();
    let close=owner.submit(Request::Close(file)).ok().unwrap();
    state.borrow_mut().hold_reads=true;
    let mut blocked=false;
    for _ in 0..100 {
        assert!(!owner.poll());
        if owner.prepare_progress()==Ok(ProgressState::Pending){blocked=true;break}
    }
    assert!(blocked,"queued close must not hide the pending predecessor");
    assert_eq!(owner.outstanding(),2);
    state.borrow_mut().hold_reads=false;
    let mut completed=0;
    for _ in 0..200 {
        if owner.poll(){
            assert_eq!(owner.prepare_progress(),Ok(ProgressState::Ready));
            let (id,result)=owner.take().unwrap();
            if completed==0 {
                assert_eq!(id,read);
                assert!(matches!(result,Ok(SessionEvent::Read(bytes)) if bytes==expected[..4096]));
            }else{
                assert_eq!(id,close);assert!(matches!(result,Ok(SessionEvent::Closed(actual)) if actual==file));
            }
            completed+=1;if completed==2 {
                assert_eq!(owner.outstanding(),0);
                for _ in 0..10000{
                    if !owner.has_background_reads(){break}
                    assert!(!owner.poll(),"close has already acknowledged; speculation has no reply");
                    assert!(owner.take().is_none());
                }
                assert!(!owner.has_background_reads(),"autonomous background retirement must finish");
                assert!(!owner.failed());assert_eq!(owner.outstanding(),0);
                let session=owner.into_session().ok().unwrap();
                assert!(session.release().is_ok());return
            }
        }
    }
    panic!("pending read and close did not resume")
}

#[test]
fn owner_metadata_progress_arms_pending_lookup_and_resumes(){
    use aluminos_ext4::{ProgressState,ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,state,_)=contiguous_regular_file_size(8192);
    let (session,_file)=ReadSession::from_handle(open_named(disk,"/batch-data")).unwrap();
    let mut owner=Owner::new(session.into_writable().ok().unwrap()).ok().unwrap();
    let ticket=owner.submit(Request::PathMetadata{path:"/batch-data".into(),follow:true}).ok().unwrap();
    state.borrow_mut().hold_reads=true;
    let mut blocked=false;
    for _ in 0..100 {
        assert!(!owner.poll());
        if owner.prepare_progress()==Ok(ProgressState::Pending){blocked=true;break}
    }
    assert!(blocked,"metadata lookup must expose the armed device read");
    assert!(state.borrow().wait_arms>0);
    state.borrow_mut().hold_reads=false;
    for _ in 0..10000 {
        if owner.poll(){
            assert_eq!(owner.prepare_progress(),Ok(ProgressState::Ready));
            let (id,result)=owner.take().unwrap();assert_eq!(id,ticket);
            assert!(matches!(result,Ok(SessionEvent::Metadata(stat)) if stat.size==8192));
            return
        }
        assert!(matches!(owner.prepare_progress(),Ok(ProgressState::Ready|ProgressState::Pending)));
    }
    panic!("metadata lookup did not resume")
}

#[test]
fn published_mailbox_reply_does_not_keep_idle_worker_ready(){
    use aluminos_ext4::{ProgressState,ReadSession,owner::{Owner,Request},mailbox::{Mailbox,Worker},service_progress::{ReadyBurst,Action}};
    let (disk,_)=setup();let disk=clean_disk(disk);
    let (session,file)=ReadSession::from_handle(open_file(disk)).unwrap();
    let owner=Owner::new(session.into_writable().ok().unwrap()).ok().unwrap();
    let mut worker=Worker::new(owner).ok().unwrap();let mut mailbox=Mailbox::new().unwrap();
    let ticket=mailbox.submit(Request::Metadata(file)).ok().unwrap();
    assert!(worker.quiescent());
    assert!(worker.accept(mailbox.dispatch().unwrap()).is_ok());
    assert!(!worker.quiescent(),"accepted metadata still needs progress");
    let reply=worker.poll().expect("cached metadata reply");
    assert!(mailbox.publish(reply).is_ok());
    assert_eq!(mailbox.outstanding(),1);assert_eq!(mailbox.ready(ticket),Ok(true));
    let progress=worker.prepare_progress().unwrap();assert_eq!(progress,ProgressState::Cooperative);
    assert_eq!(ReadyBurst::default().after_step(progress,false),Action::Yield);
    assert!(mailbox.take(ticket).unwrap().unwrap().is_ok());
    assert!(worker.quiescent());
}

#[test]
fn worker_quiescence_requires_background_dma_retirement(){
    use aluminos_ext4::mailbox::Worker;
    let (owner,_,state,_)=owner_with_pending_readahead();
    let mut worker=Worker::new(owner).ok().unwrap();
    state.borrow_mut().hold_reads=true;
    for _ in 0..8 {
        assert!(!worker.quiescent(),"no client reply does not mean no DMA");
        assert!(worker.poll().is_none());
    }
    state.borrow_mut().hold_reads=false;
    for _ in 0..10000 {
        if worker.quiescent(){return}
        assert!(worker.poll().is_none(),"speculation cannot create a client reply");
    }
    panic!("background read did not retire");
}

#[test]
fn readahead_is_submitted_while_demand_is_still_in_flight(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,state,expected)=contiguous_regular_file_size(128*1024);
    let (session,file)=ReadSession::from_handle(open_named(disk,"/batch-data")).unwrap();
    let mut owner=Owner::new(session.into_writable().ok().unwrap()).ok().unwrap();
    state.borrow_mut().hold_reads=true;
    state.borrow_mut().read_counts.clear();
    let ticket=owner.submit(Request::Read{file,offset:0,length:4096}).ok().unwrap();
    for _ in 0..100 {owner.poll();assert!(owner.take().is_none());if state.borrow().read_counts.len()==2{break}}
    assert_eq!(state.borrow().read_counts,vec![8,120],"demand must submit first, followed by its independent successor before completion");
    for _ in 0..20{owner.poll();assert!(owner.take().is_none());}
    assert_eq!(state.borrow().read_counts.len(),2,"speculation remains bounded");
    state.borrow_mut().hold_reads=false;
    let mut replied=false;
    for _ in 0..10000{
        owner.poll();if let Some((id,result))=owner.take(){assert_eq!(id,ticket);assert!(!replied);replied=true;assert!(matches!(result,Ok(SessionEvent::Read(bytes)) if bytes==expected[..4096]));}
        if replied&&!owner.has_background_reads(){break}
    }
    assert!(replied);assert!(!owner.has_background_reads());assert!(!owner.failed());
    let mut session=owner.into_session().ok().unwrap();session.close(file).unwrap();assert!(session.release().is_ok());
}

#[test]
fn readahead_retains_successor_while_previous_window_owns_dma(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,state,expected)=contiguous_regular_file_size(128*1024);
    let (session,file)=ReadSession::from_handle(open_named(disk,"/batch-data")).unwrap();
    let mut owner=Owner::new(session.into_writable().ok().unwrap()).ok().unwrap();
    state.borrow_mut().hold_reads=true;state.borrow_mut().read_counts.clear();
    let first=owner.submit(Request::Read{file,offset:0,length:4096}).ok().unwrap();
    for _ in 0..100{owner.poll();assert!(owner.take().is_none());if state.borrow().read_counts.len()==2{break}}
    assert_eq!(state.borrow().read_counts,vec![8,120]);
    let second=owner.submit(Request::Read{file,offset:4096,length:4096}).ok().unwrap();
    for _ in 0..100{owner.poll();assert!(owner.take().is_none());}
    assert_eq!(state.borrow().read_counts.len(),2,"overlapping demand and successor must wait for retained DMA");
    state.borrow_mut().hold_reads=false;
    let mut replies=Vec::new();
    for _ in 0..10000{
        owner.poll();while let Some((id,result))=owner.take(){
            assert!(!replies.contains(&id));let offset=if id==first{0}else{assert_eq!(id,second);4096};
            assert!(matches!(result,Ok(SessionEvent::Read(bytes)) if bytes==expected[offset..offset+4096]));replies.push(id);
        }
        if replies.len()==2&&!owner.has_background_reads(){break}
    }
    assert_eq!(replies.len(),2);assert!(!owner.has_background_reads());assert!(!owner.failed());
    assert!(state.borrow().read_counts.contains(&128),"busy predecessor must not discard the growing successor");
    let mut session=owner.into_session().ok().unwrap();session.close(file).unwrap();assert!(session.release().is_ok());
}

#[test]
fn readahead_pending_marker_is_shared_by_independent_open_descriptions(){
    use aluminos_ext4::{ReadSession,SessionEvent,owner::{Owner,Request}};
    let (disk,state,expected)=contiguous_regular_file_size(128*1024);
    let (session,file)=ReadSession::from_handle(open_named(disk,"/batch-data")).unwrap();
    let mut session=session.into_writable().ok().unwrap();
    session.open_path("/batch-data").unwrap();
    let SessionEvent::Opened(other,_)=session_event(&mut session)else{panic!("second open")};
    let mut owner=Owner::new(session).ok().unwrap();
    state.borrow_mut().hold_reads=true;state.borrow_mut().read_counts.clear();
    let first=owner.submit(Request::Read{file,offset:0,length:4096}).ok().unwrap();
    for _ in 0..100{owner.poll();assert!(owner.take().is_none());if state.borrow().read_counts.len()==2{break}}
    assert_eq!(state.borrow().read_counts,vec![8,120]);
    let second=owner.submit(Request::Read{file:other,offset:4096,length:4096}).ok().unwrap();
    for _ in 0..100{owner.poll();assert!(owner.take().is_none());}
    assert_eq!(state.borrow().read_counts.len(),2,"overlapping demand and successor must wait for retained DMA");
    state.borrow_mut().hold_reads=false;
    let mut replies=Vec::new();
    for _ in 0..10000{
        owner.poll();while let Some((id,result))=owner.take(){
            assert!(!replies.contains(&id));let offset=if id==first{0}else{assert_eq!(id,second);4096};
            assert!(matches!(result,Ok(SessionEvent::Read(bytes)) if bytes==expected[offset..offset+4096]));replies.push(id);
        }
        if replies.len()==2&&!owner.has_background_reads(){break}
    }
    assert_eq!(replies.len(),2);assert!(!owner.has_background_reads());assert!(!owner.failed());
    assert!(state.borrow().read_counts.contains(&128),"busy predecessor must not discard the growing successor");
    let mut session=owner.into_session().ok().unwrap();session.close(other).unwrap();session.close(file).unwrap();assert!(session.release().is_ok());
}

#[test]
fn boot_mount_replays_then_leaves_a_clean_root_untouched() {
    let (disk, state) = setup();
    state.borrow_mut().usb_transfer = true;
    state.borrow_mut().read_depth = 1;
    let disk = aluminos_block::cache::Cache::with_limits(disk, 65536, aluminos_block::cache::DEFAULT_CLEAN_BYTES).ok().unwrap();
    let mut polls = 0;
    let mut idle = 0;
    let disk = aluminos_ext4::recover_for_mount(disk, |completed| {
        polls += 1;
        idle = if completed { 0 } else { idle + 1 };
        if idle > 100 { return Err(Io::Timeout); }
        Ok(())
    }).unwrap();
    assert!(polls > 100);
    let writes = state.borrow().writes;
    assert!(writes > 0);
    let disk = aluminos_ext4::recover_for_mount(disk, |_| Ok(())).unwrap();
    assert_eq!(state.borrow().writes, writes);
    let mut mount = aluminos_ext4::ReadMount::start(disk).unwrap();
    while mount.poll().unwrap().is_none() {}
}

#[test]
fn boot_mount_propagates_replay_flush_failure() {
    let (disk, state) = setup();
    state.borrow_mut().fail_flush = true;
    assert!(matches!(aluminos_ext4::recover_for_mount(disk, |_| Ok(())), Err(Error::Io(Io::Device))));
    assert!(state.borrow().stable.is_empty());
}

#[test]
fn boot_mount_times_out_a_stalled_read_without_writing() {
    let (disk, state) = setup();
    state.borrow_mut().hold_reads = true;
    let mut polls = 0;
    let result = aluminos_ext4::recover_for_mount(disk, |completed| {
        assert!(!completed);
        polls += 1;
        if polls == 8 { return Err(Io::Timeout); }
        Ok(())
    });
    assert!(matches!(result, Err(Error::Io(Io::Timeout))));
    assert_eq!(state.borrow().writes, 0);
}

#[test]
fn large_ordered_append_supports_256k_and_1mib_with_coalesced_writes_and_fsck() {
    use aluminos_ext4::{ReadSession, SessionEvent};
    for large_transfers in [false, true] {
        let (disk, state) = setup();
        state.borrow_mut().large_transfers = large_transfers;
        let disk = clean_disk(disk);
        let mut expected = read_contents(fresh_stable(state.borrow().stable.clone()));
        let (session, file) = ReadSession::from_handle(open_file(disk)).unwrap();
        let mut session = session.into_writable().ok().unwrap();
        for (index, length) in [256 * 1024usize, aluminos_ext4::MAX_WRITE_BYTES].into_iter().enumerate() {
            state.borrow_mut().write_log.clear();
            let input: Vec<u8> = (0..length).map(|i| ((i * 29 + index * 7 + 11) % 251) as u8).collect();
            session.append(file, &input, 123456800 + index as u64, 0).unwrap();
            let SessionEvent::Written { file: actual, bytes, next } = session_event(&mut session) else {
                panic!("large append event");
            };
            expected.extend_from_slice(&input);
            assert_eq!((actual, bytes, next), (file, length, expected.len() as u64));
            assert!(state.borrow().volatile.is_empty());
            assert_eq!(state.borrow().stable[&2][96] & 4, 0);
            let max_write = state.borrow().write_log.iter().map(|&(_, len)| len).max().unwrap_or(0);
            if large_transfers {
                let expected_max = length.min(1024 * 1024);
                assert_eq!(
                    max_write, expected_max,
                    "contiguous data run should coalesce up to 1 MiB mock transfer limit"
                );
            } else {
                assert_eq!(max_write, 65536, "contiguous data run should coalesce up to 128-sector transfer limit");
            }
        }
        session.close(file).unwrap();
        assert!(session.release().is_ok());
        assert_eq!(read_contents(fresh_stable(state.borrow().stable.clone())), expected);
        let label = if large_transfers { "ordered-1mib-large" } else { "ordered-1mib-64k" };
        let path = save_image(&state.borrow(), label);
        let check = std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
        assert!(check.status.success(), "{} {}", String::from_utf8_lossy(&check.stdout), String::from_utf8_lossy(&check.stderr));
        let cat = std::process::Command::new("debugfs").args(["-R", "cat /extent-probe"]).arg(&path).output().unwrap();
        assert!(cat.status.success());
        assert_eq!(cat.stdout, expected);
    }
}

#[test]
fn large_unaligned_crossing_eof_and_gap_write_pass_fsck() {
    use aluminos_ext4::{ReadSession, SessionEvent};
    // Case 1: unaligned overwrite crossing EOF with > 64 KiB payload.
    {
        let (disk, state) = setup();
        let disk = clean_disk(disk);
        let (session, file) = ReadSession::from_handle(open_file(disk)).unwrap();
        let mut session = session.into_writable().ok().unwrap();
        session.truncate(file, 0, 300, 0).unwrap();
        assert!(matches!(session_event(&mut session), SessionEvent::Truncated { .. }));
        session.append(file, &[b'R'; 5000], 300, 0).unwrap();
        assert!(matches!(session_event(&mut session), SessionEvent::Written { .. }));
        let mut expected = vec![b'R'; 5000];
        let payload: Vec<u8> = (0..100_000usize).map(|i| ((i * 13 + 5) % 251) as u8).collect();
        expected.resize(137 + payload.len(), 0);
        expected[137..].copy_from_slice(&payload);
        session.overwrite_at(file, 137, &payload, 301, 0).unwrap();
        assert!(matches!(
            session_event(&mut session),
            SessionEvent::Written { bytes, next, .. } if bytes == payload.len() && next == expected.len() as u64
        ));
        session.close(file).unwrap();
        assert!(session.release().is_ok());
        assert_eq!(read_contents(fresh_stable(state.borrow().stable.clone())), expected);
        let path = save_image(&state.borrow(), "ordered-unaligned-crossing");
        let check = std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
        assert!(check.status.success(), "{} {}", String::from_utf8_lossy(&check.stdout), String::from_utf8_lossy(&check.stderr));
        let cat = std::process::Command::new("debugfs").args(["-R", "cat /extent-probe"]).arg(&path).output().unwrap();
        assert!(cat.status.success());
        assert_eq!(cat.stdout, expected);
    }
    // Case 2: sparse gap write with partial EOF tail block and > 64 KiB payload.
    {
        let (disk, state) = setup();
        let disk = clean_disk(disk);
        patch_inode(&state, |raw| raw[4..8].copy_from_slice(&69600u32.to_le_bytes()));
        let mut expected = read_contents(fresh_stable(state.borrow().stable.clone()));
        let payload: Vec<u8> = (0..100_000usize).map(|i| ((i * 17 + 9) % 251) as u8).collect();
        expected.resize(90001 + payload.len(), 0);
        expected[90001..].copy_from_slice(&payload);
        let (session, file) = ReadSession::from_handle(open_file(disk)).unwrap();
        let mut session = session.into_writable().ok().unwrap();
        session.overwrite_at(file, 90001, &payload, 302, 0).unwrap();
        assert!(matches!(
            session_event(&mut session),
            SessionEvent::Written { bytes, next, .. } if bytes == payload.len() && next == expected.len() as u64
        ));
        session.close(file).unwrap();
        assert!(session.release().is_ok());
        assert_eq!(read_contents(fresh_stable(state.borrow().stable.clone())), expected);
        let path = save_image(&state.borrow(), "ordered-sparse-gap");
        let check = std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
        assert!(check.status.success(), "{} {}", String::from_utf8_lossy(&check.stdout), String::from_utf8_lossy(&check.stderr));
        let cat = std::process::Command::new("debugfs").args(["-R", "cat /extent-probe"]).arg(&path).output().unwrap();
        assert!(cat.status.success());
        assert_eq!(cat.stdout, expected);
    }
}

#[test]
fn large_inplace_overwrite_uses_zero_read_fast_path_and_passes_fsck() {
    use aluminos_ext4::{ReadSession, SessionEvent};
    let (disk, state) = setup();
    let disk = clean_disk(disk);
    let (session, file) = ReadSession::from_handle(open_file(disk)).unwrap();
    let mut session = session.into_writable().ok().unwrap();
    session.truncate(file, 0, 300, 0).unwrap();
    assert!(matches!(session_event(&mut session), SessionEvent::Truncated { .. }));
    let initial = vec![b'A'; 256 * 1024];
    session.append(file, &initial, 300, 0).unwrap();
    assert!(matches!(session_event(&mut session), SessionEvent::Written { bytes: 262144, .. }));

    // Full-block aligned in-place overwrite (SQLite/Postgres DB page flush pattern).
    state.borrow_mut().read_counts.clear();
    state.borrow_mut().write_log.clear();
    let updated: Vec<u8> = (0..256 * 1024usize).map(|i| ((i * 31 + 1) % 251) as u8).collect();
    session.overwrite_at(file, 0, &updated, 301, 0).unwrap();
    assert!(matches!(
        session_event(&mut session),
        SessionEvent::Written { bytes: 262144, next: 262144, .. }
    ));
    let reads = state.borrow().read_counts.len();
    assert!(reads < 24, "full-block overwrite should not RMW all 64 data blocks (reads={reads})");
    let max_write = state.borrow().write_log.iter().map(|&(_, len)| len).max().unwrap_or(0);
    assert_eq!(max_write, 65536, "in-place overwrite data should coalesce into multi-block writes");

    session.close(file).unwrap();
    assert!(session.release().is_ok());
    assert_eq!(read_contents(fresh_stable(state.borrow().stable.clone())), updated);
    let path = save_image(&state.borrow(), "ordered-inplace-overwrite");
    let check = std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
    assert!(check.status.success(), "{} {}", String::from_utf8_lossy(&check.stdout), String::from_utf8_lossy(&check.stderr));
    let cat = std::process::Command::new("debugfs").args(["-R", "cat /extent-probe"]).arg(&path).output().unwrap();
    assert!(cat.status.success());
    assert_eq!(cat.stdout, updated);
}

#[test]
fn ordered_write_flushes_data_before_metadata_commit_and_recovers_all_power_cuts() {
    use aluminos_ext4::{ReadSession, SessionEvent};
    let (disk, state) = setup();
    let disk = clean_disk(disk);
    let original = read_contents(fresh_stable(state.borrow().stable.clone()));
    let payload: Vec<u8> = (0..96 * 1024usize).map(|i| ((i * 23 + 7) % 251) as u8).collect();
    let mut expected = original.clone();
    expected.extend_from_slice(&payload);

    let (session, file) = ReadSession::from_handle(open_file(disk)).unwrap();
    let mut session = session.into_writable().ok().unwrap();
    state.borrow_mut().write_log.clear();
    session.append(file, &payload, 123456900, 0).unwrap();
    let mut cuts = Vec::new();
    let mut finished = false;
    for _ in 0..20000 {
        let done = session.poll().unwrap();
        let ack = matches!(done, Some(SessionEvent::Written { .. }));
        assert!(done.is_none() || ack);
        let s = state.borrow();
        cuts.push((s.stable.clone(), ack));
        let mut early = s.stable.clone();
        merge_writes(&mut early, s.volatile.clone());
        cuts.push((early, ack));
        if ack {
            finished = true;
            break;
        }
    }
    assert!(finished);

    // Verify C2 data=ordered barrier ordering: coalesced data writes -> covering FLUSH -> commit block.
    let log = state.borrow().write_log.clone();
    let first_sb_dirty = log.iter().position(|&(sector, _)| sector == 2).expect("dirty superblock write");
    let first_data_write = log.iter().position(|&(_, len)| len > 4096).expect("coalesced data write");
    let last_data_write = log.iter().rposition(|&(_, len)| len > 4096).expect("last coalesced data write");
    assert!(first_data_write < first_sb_dirty && last_data_write < first_sb_dirty, "data writes must precede metadata commit");
    let flushes_after_data: Vec<usize> = log[last_data_write + 1..]
        .iter()
        .enumerate()
        .filter_map(|(i, &(sector, _))| (sector == u64::MAX).then_some(last_data_write + 1 + i))
        .collect();
    assert!(flushes_after_data.len() >= 2, "covering flush must precede journal commit block");

    session.close(file).unwrap();
    assert!(session.release().is_ok());

    // Power cut at every step must recover cleanly to exact original or exact expected bytes.
    let mut ack_count = 0usize;
    for (stable, ack) in cuts {
        let dirty = stable[&2][96] & 4 != 0;
        let disk = fresh_stable(stable);
        let actual = read_contents(if dirty { clean_disk(disk) } else { disk });
        assert!(actual == original || actual == expected, "ordered write power cut exposed partial/corrupt data");
        if ack {
            assert_eq!(actual, expected);
            ack_count += 1;
        }
    }
    assert!(ack_count > 0);
    let path = save_image(&state.borrow(), "ordered-power-cuts");
    let check = std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
    assert!(check.status.success(), "{} {}", String::from_utf8_lossy(&check.stdout), String::from_utf8_lossy(&check.stderr));
}

#[test]
fn ordered_write_data_io_failure_never_starts_journal_commit() {
    use aluminos_ext4::ReadSession;
    for fail_flush in [false, true] {
        let (disk, state) = setup();
        let disk = clean_disk(disk);
        let original = read_contents(fresh_stable(state.borrow().stable.clone()));
        let (session, file) = ReadSession::from_handle(open_file(disk)).unwrap();
        let mut session = session.into_writable().ok().unwrap();
        state.borrow_mut().write_log.clear();
        {
            let mut s = state.borrow_mut();
            s.fail_write = !fail_flush;
            s.fail_flush = fail_flush;
        }
        session.append(file, &vec![b'Q'; 96 * 1024], 123456901, 0).unwrap();
        let mut failed = false;
        for _ in 0..20000 {
            match session.poll() {
                Ok(None) => {}
                Err(Error::Io(Io::Device)) => {
                    failed = true;
                    break;
                }
                Ok(Some(_)) => panic!("failed ordered write acknowledged"),
                Err(other) => panic!("unexpected ordered write error: {other:?}"),
            }
        }
        assert!(failed);
        assert!(session.release().is_err());
        if !fail_flush {
            assert!(
                !state.borrow().write_log.iter().any(|&(sector, _)| sector == 2),
                "journal metadata commit must never start after data write failure"
            );
        }
        assert_eq!(state.borrow().stable[&2][96] & 4, 0);
        assert_eq!(read_contents(fresh_stable(state.borrow().stable.clone())), original);
    }
}

#[test]
fn fragmented_large_append_falls_back_across_multiple_extents() {
    use aluminos_ext4::{ReadSession, SessionEvent};
    let (disk, state) = setup();
    let disk = clean_disk(disk);
    alter_allocation_bitmap(&state, 4);
    let free_before = u32::from_le_bytes(state.borrow().stable[&2][12..16].try_into().unwrap());
    let mut expected = read_contents(fresh_stable(state.borrow().stable.clone()));
    let payload: Vec<u8> = (0..256 * 1024usize).map(|i| ((i * 37 + 3) % 251) as u8).collect();
    expected.extend_from_slice(&payload);

    let (session, file) = ReadSession::from_handle(open_file(disk)).unwrap();
    let mut session = session.into_writable().ok().unwrap();
    session.append(file, &payload, 123456902, 0).unwrap();
    let SessionEvent::Written { bytes, next, .. } = session_event(&mut session) else {
        panic!("fragmented append event");
    };
    assert_eq!((bytes, next), (payload.len(), expected.len() as u64));
    session.close(file).unwrap();
    assert!(session.release().is_ok());

    let free_after = u32::from_le_bytes(state.borrow().stable[&2][12..16].try_into().unwrap());
    assert_eq!(free_after, free_before - 64);
    assert_eq!(read_contents(fresh_stable(state.borrow().stable.clone())), expected);
    let path = save_image(&state.borrow(), "ordered-fragmented-256k");
    let cat = std::process::Command::new("debugfs").args(["-R", "cat /extent-probe"]).arg(&path).output().unwrap();
    assert!(cat.status.success());
    assert_eq!(cat.stdout, expected);
}

#[test]
fn owner_m4a_and_m4b_non_conflicting_reads_and_metadata_overtake_and_overlap_active_mutation() {
    use aluminos_ext4::{CreateOptions, ReadSession, SessionEvent, owner::{Owner, Request}};
    let (disk, _state) = setup();
    let disk = clean_disk(disk);
    let (session, file_a) = ReadSession::from_handle(open_file(disk)).unwrap();
    let mut session = session.into_writable().ok().unwrap();
    session.open_directory("/").unwrap();
    let SessionEvent::Opened(root, _) = session_event(&mut session) else { panic!("root") };
    // Create a second independent file `/peer-read` with known bytes.
    let opts = CreateOptions { mode: 0o100644, uid: 0, gid: 0, seconds: 123456800, nanoseconds: 0, generation: 1 };
    session.create(root, "peer-read", opts).unwrap();
    let SessionEvent::Created { inode: peer_ino, .. } = session_event(&mut session) else { panic!("create peer") };
    session.open_inode(peer_ino).unwrap();
    let SessionEvent::Opened(file_b, _) = session_event(&mut session) else { panic!("open peer") };
    let peer_bytes: Vec<u8> = (0..8192usize).map(|i| ((i * 19 + 7) % 251) as u8).collect();
    session.append(file_b, &peer_bytes, 123456801, 0).unwrap();
    assert!(matches!(session_event(&mut session), SessionEvent::Written { bytes: 8192, .. }));
    session.close(root).unwrap();

    let mut owner = Owner::new(session).ok().unwrap();
    // M4a: Queue Write(file_a), conflicting Read(file_a), non-conflicting Read(file_b), and Metadata(file_b).
    let w_a = owner.submit(Request::Write { file: file_a, offset: Some(0), bytes: b"m4-mut".to_vec(), seconds: 123456810, nanos: 0 }).ok().unwrap();
    let r_a = owner.submit(Request::Read { file: file_a, offset: 0, length: 6 }).ok().unwrap();
    let r_b = owner.submit(Request::Read { file: file_b, offset: 0, length: 4096 }).ok().unwrap();
    let m_b = owner.submit(Request::Metadata(file_b)).ok().unwrap();

    let mut order = Vec::new();
    for _ in 0..20000 {
        owner.poll();
        while let Some((id, res)) = owner.take() {
            let ev = res.unwrap();
            if id == r_b {
                let SessionEvent::Read(bytes) = ev else { panic!("read b") };
                assert_eq!(bytes.as_ref(), &peer_bytes[..4096]);
            } else if id == r_a {
                let SessionEvent::Read(bytes) = ev else { panic!("read a") };
                assert_eq!(bytes.as_ref(), b"m4-mut");
            } else if id == m_b {
                let SessionEvent::Metadata(st) = ev else { panic!("meta b") };
                assert_eq!(st.inode, peer_ino);
            } else {
                assert_eq!(id, w_a);
                assert!(matches!(ev, SessionEvent::Written { bytes: 6, .. }));
            }
            order.push(id);
        }
        if order.len() == 4 { break; }
    }
    assert_eq!(order.len(), 4);
    let pos_wa = order.iter().position(|&id| id == w_a).unwrap();
    let pos_ra = order.iter().position(|&id| id == r_a).unwrap();
    let pos_rb = order.iter().position(|&id| id == r_b).unwrap();
    let pos_mb = order.iter().position(|&id| id == m_b).unwrap();
    assert!(pos_rb < pos_wa, "non-conflicting Read(file_b) must overtake Write(file_a): {order:?}");
    assert!(pos_mb < pos_wa, "non-conflicting Metadata(file_b) must overtake Write(file_a): {order:?}");
    assert!(pos_ra > pos_wa, "conflicting Read(file_a) must wait for Write(file_a): {order:?}");

    // M4b: Start a multi-stage Write(file_a) so it is actively in progress, then
    // submit Read(file_b) mid-mutation and verify Read(file_b) finishes BEFORE Write(file_a)!
    let w_a2 = owner.submit(Request::Write { file: file_a, offset: Some(0), bytes: b"active".to_vec(), seconds: 123456820, nanos: 0 }).ok().unwrap();
    // Poll 2 turns so Write(file_a) is actively running inside the Mux foreground port.
    assert!(!owner.poll());
    assert!(!owner.poll());
    let r_b2 = owner.submit(Request::Read { file: file_b, offset: 4096, length: 4096 }).ok().unwrap();
    let mut order2 = Vec::new();
    for _ in 0..20000 {
        owner.poll();
        while let Some((id, res)) = owner.take() {
            let ev = res.unwrap();
            if id == r_b2 {
                let SessionEvent::Read(bytes) = ev else { panic!("read b2") };
                assert_eq!(bytes.as_ref(), &peer_bytes[4096..8192]);
            } else {
                assert_eq!(id, w_a2);
                assert!(matches!(ev, SessionEvent::Written { bytes: 6, .. }));
            }
            order2.push(id);
        }
        if order2.len() == 2 { break; }
    }
    assert_eq!(order2, vec![r_b2, w_a2], "Read(file_b) must complete concurrently before active Write(file_a)");

    // Drain any background readahead and release cleanly.
    for _ in 0..10000 {
        if !owner.has_background_reads() { break; }
        assert!(!owner.poll());
    }
    let mut session = owner.into_session().ok().unwrap();
    session.close(file_a).unwrap();
    session.close(file_b).unwrap();
    assert!(session.release().is_ok());
}

fn poll_event<D: BlockDevice>(session: &mut aluminos_ext4::ReadSession<D>) -> aluminos_ext4::SessionEvent {
    for _ in 0..30000 {
        if let Some(ev) = session.poll().unwrap() {
            return ev;
        }
    }
    panic!("session event timeout")
}

#[test]
fn m5_journal_pipeline_uses_1_flush_1_fua_on_nvme_and_2_flushes_without_fua() {
    use aluminos_block::cache::Cache;
    use aluminos_ext4::{ReadMount, SessionEvent};

    for use_fua in [true, false] {
        let (disk, state) = setup();
        let disk = clean_disk(disk);
        state.borrow_mut().fua = use_fua;
        let cache = Cache::new(disk, 256 * 1024).ok().unwrap();
        let mut mount = ReadMount::start(cache).unwrap();
        let session = loop {
            if let Some(s) = mount.poll().unwrap() { break s; }
        };
        let mut session = session.into_writable().ok().unwrap();
        session.enable_lazy_checkpoint();

        session.open_directory("/").unwrap();
        let SessionEvent::Opened(root, _) = poll_event(&mut session) else { panic!("open root") };
        let opts = aluminos_ext4::CreateOptions { uid: 0, gid: 0, mode: 0o100644, seconds: 123456900, nanoseconds: 0, generation: 1 };
        session.create(root, "m5-pipe", opts).unwrap();
        let SessionEvent::Created { inode, .. } = poll_event(&mut session) else { panic!("create") };
        session.open_inode(inode).unwrap();
        let SessionEvent::Opened(file, _) = poll_event(&mut session) else { panic!("open") };
        // First write activates dirty superblock + journal header (already active from create!).
        // Subsequent writes in the active ring must use EXACTLY 1 FLUSH + 1 FUA on NVMe
        // and EXACTLY 2 FLUSHes + 0 FUA on non-FUA devices!
        for step in 0..5u8 {
            let f0 = state.borrow().flushes;
            let fua0 = state.borrow().fua_writes;
            let data = vec![b'A' + step; 4096];
            session.append(file, &data, 123456910 + u64::from(step), 0).unwrap();
            assert!(matches!(poll_event(&mut session), SessionEvent::Written { bytes: 4096, .. }));
            let df = state.borrow().flushes - f0;
            let dfua = state.borrow().fua_writes - fua0;
            if use_fua {
                assert_eq!((df, dfua), (1, 1), "NVMe FUA active-ring append #{step} must use 1 FLUSH + 1 FUA");
            } else {
                assert_eq!((df, dfua), (2, 0), "non-FUA active-ring append #{step} must use 2 FLUSH + 0 FUA");
            }
        }
        // Read back while home writes are still lazily buffered in Cache::dirty (C4 RAW hit!).
        session.read_at(file, 0, 5 * 4096).unwrap();
        let SessionEvent::Read(bytes) = poll_event(&mut session) else { panic!("read") };
        assert_eq!(bytes.len(), 5 * 4096);
        for step in 0..5usize {
            assert!(bytes[step * 4096..(step + 1) * 4096].iter().all(|&b| b == b'A' + step as u8));
        }

        // Clean shutdown checkpoint must flush home blocks, empty journal, clear INCOMPAT_RECOVER,
        // and pass e2fsck -fn!
        assert!(session.has_uncheckpointed_journal());
        session.close(file).unwrap();
        session.close(root).unwrap();
        assert!(session.checkpoint_journal(true).unwrap());
        for _ in 0..20000 {
            if session.is_idle() { break; }
            assert!(session.poll().unwrap().is_none());
        }
        assert!(session.is_idle());
        assert!(!session.has_uncheckpointed_journal());
        let cache = session.release().ok().expect("release after clean checkpoint");
        let _disk = cache.into_inner().ok().expect("clean cache after checkpoint");
        assert!(state.borrow().volatile.is_empty());
        assert_eq!(state.borrow().stable[&2][96] & 4, 0, "INCOMPAT_RECOVER must be clear after clean checkpoint");
        let path = save_image(&state.borrow(), if use_fua { "m5-pipe-fua" } else { "m5-pipe-nofua" });
        let check = std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
        assert!(check.status.success(), "{} {}", String::from_utf8_lossy(&check.stdout), String::from_utf8_lossy(&check.stderr));
    }
}

#[test]
fn m5_lazy_checkpoint_active_ring_and_power_cut_1000_seeds() {
    use aluminos_block::cache::Cache;
    use aluminos_ext4::{ReadMount, SessionEvent};

    // Deterministic xorshift64* PRNG for seeded PowerCut volatile-subset simulation.
    fn next_u64(state: &mut u64) -> u64 {
        let mut x = *state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        *state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct FsSnapshot {
        // Expected contents of /m5-a, /m5-b, /m5-c (None if absent).
        a: Option<Vec<u8>>,
        b: Option<Vec<u8>>,
        c: Option<Vec<u8>>,
    }

    fn read_optional(session: &mut aluminos_ext4::ReadSession<Disk>, path: &str) -> Option<Vec<u8>> {
        session.open_path(path).unwrap();
        let opened = loop {
            match session.poll() {
                Ok(None) => {}
                Ok(Some(SessionEvent::Opened(id, meta))) => break Some((id, meta.size as usize)),
                Err(Error::NotFound) => break None,
                Err(e) => panic!("unexpected open {path}: {e:?}"),
                Ok(Some(_)) => panic!("unexpected event opening {path}"),
            }
        };
        let (id, len) = opened?;
        let mut out = Vec::with_capacity(len);
        let mut off = 0u64;
        while out.len() < len {
            let want = (len - out.len()).min(65536);
            session.read_at(id, off, want).unwrap();
            let SessionEvent::Read(chunk) = poll_event(session) else { panic!("read") };
            out.extend_from_slice(&chunk);
            off += chunk.len() as u64;
        }
        session.close(id).unwrap();
        Some(out)
    }

    fn inspect_recovered(stable: BTreeMap<u64, Vec<u8>>) -> FsSnapshot {
        let disk = fresh_stable(stable);
        let disk = aluminos_ext4::recover_for_mount(disk, |_| Ok(())).expect("recover_for_mount");
        let mut mount = ReadMount::start(disk).expect("ReadMount after recovery");
        let mut session = loop {
            if let Some(s) = mount.poll().expect("mount poll") { break s; }
        };
        let snap = FsSnapshot {
            a: read_optional(&mut session, "/m5-a"),
            b: read_optional(&mut session, "/m5-b"),
            c: read_optional(&mut session, "/m5-c"),
        };
        let _ = session.release().ok().expect("release read session");
        snap
    }

    // Run both FUA (NVMe) and non-FUA (virtio) tracks, 500 seeds each = 1000 seeds total!
    let mut total_seeds = 0usize;
    for use_fua in [true, false] {
        let (disk, state) = setup();
        let disk = clean_disk(disk);
        state.borrow_mut().fua = use_fua;
        let cache = Cache::new(disk, 256 * 1024).ok().unwrap();
        let mut mount = ReadMount::start(cache).unwrap();
        let session = loop {
            if let Some(s) = mount.poll().unwrap() { break s; }
        };
        let mut session = session.into_writable().ok().unwrap();
        session.enable_lazy_checkpoint();

        session.open_directory("/").unwrap();
        let SessionEvent::Opened(root, _) = poll_event(&mut session) else { panic!("root") };

        // Track valid state milestones and every intermediate disk cut `(stable, volatile, min_idx, max_idx)`.
        let mut milestones: Vec<FsSnapshot> = vec![FsSnapshot { a: None, b: None, c: None }];
        let mut cuts: Vec<(BTreeMap<u64, Vec<u8>>, BTreeMap<u64, Vec<u8>>, usize, usize)> = Vec::new();

        let record_step = |session: &mut aluminos_ext4::WriteSession<Cache<Disk>>,
                           state: &Rc<RefCell<State>>,
                           cuts: &mut Vec<(BTreeMap<u64, Vec<u8>>, BTreeMap<u64, Vec<u8>>, usize, usize)>,
                           prev_idx: usize,
                           next_idx: usize| -> SessionEvent {
            for _ in 0..30000 {
                let done = session.poll().unwrap();
                let s = state.borrow();
                let ack = done.is_some();
                cuts.push((
                    s.stable.clone(),
                    s.volatile.clone(),
                    if ack { next_idx } else { prev_idx },
                    next_idx,
                ));
                if let Some(ev) = done {
                    return ev;
                }
            }
            panic!("op timeout");
        };

        let opts = aluminos_ext4::CreateOptions { uid: 0, gid: 0, mode: 0o100644, seconds: 123457000, nanoseconds: 0, generation: 1 };

        // Tx 1: Create /m5-a
        milestones.push(FsSnapshot { a: Some(vec![]), b: None, c: None });
        session.create(root, "m5-a", opts).unwrap();
        let SessionEvent::Created { inode: ino_a, .. } = record_step(&mut session, &state, &mut cuts, 0, 1) else { panic!() };
        session.open_inode(ino_a).unwrap();
        let SessionEvent::Opened(fa, _) = poll_event(&mut session) else { panic!() };

        // Tx 2: Append 8 KiB to /m5-a
        let a1: Vec<u8> = (0..8192usize).map(|i| ((i * 7 + 3) % 251) as u8).collect();
        milestones.push(FsSnapshot { a: Some(a1.clone()), b: None, c: None });
        session.append(fa, &a1, 123457001, 0).unwrap();
        assert!(matches!(record_step(&mut session, &state, &mut cuts, 1, 2), SessionEvent::Written { bytes: 8192, .. }));

        // Tx 3: Overwrite middle of /m5-a
        let mut a2 = a1.clone();
        a2[1024..2048].fill(0x5A);
        milestones.push(FsSnapshot { a: Some(a2.clone()), b: None, c: None });
        session.overwrite_at(fa, 1024, &vec![0x5A; 1024], 123457002, 0).unwrap();
        assert!(matches!(record_step(&mut session, &state, &mut cuts, 2, 3), SessionEvent::Written { bytes: 1024, .. }));

        // Tx 4: Create /m5-b
        milestones.push(FsSnapshot { a: Some(a2.clone()), b: Some(vec![]), c: None });
        session.create(root, "m5-b", opts).unwrap();
        let SessionEvent::Created { inode: ino_b, .. } = record_step(&mut session, &state, &mut cuts, 3, 4) else { panic!() };
        session.open_inode(ino_b).unwrap();
        let SessionEvent::Opened(fb, _) = poll_event(&mut session) else { panic!() };

        // Tx 5: Append 4 KiB to /m5-b
        let b1 = vec![0xB7u8; 4096];
        milestones.push(FsSnapshot { a: Some(a2.clone()), b: Some(b1.clone()), c: None });
        session.append(fb, &b1, 123457003, 0).unwrap();
        assert!(matches!(record_step(&mut session, &state, &mut cuts, 4, 5), SessionEvent::Written { bytes: 4096, .. }));

        // Tx 6: Truncate /m5-a down to 3000 bytes
        let a3 = a2[..3000].to_vec();
        milestones.push(FsSnapshot { a: Some(a3.clone()), b: Some(b1.clone()), c: None });
        session.truncate(fa, 3000, 123457004, 0).unwrap();
        assert!(matches!(record_step(&mut session, &state, &mut cuts, 5, 6), SessionEvent::Truncated { size: 3000, .. }));

        // Tx 7: fsync /m5-a (must preserve milestone 6!)
        session.fsync(fa).unwrap();
        assert!(matches!(record_step(&mut session, &state, &mut cuts, 6, 6), SessionEvent::Synced(_)));

        // Tx 8: Rename /m5-b -> /m5-c
        session.close(fb).unwrap();
        milestones.push(FsSnapshot { a: Some(a3.clone()), b: None, c: Some(b1.clone()) });
        session.rename_noreplace(root, "m5-b", "m5-c", 123457005, 0).unwrap();
        assert!(matches!(record_step(&mut session, &state, &mut cuts, 6, 7), SessionEvent::Renamed { .. }));

        // Tx 9: Unlink /m5-c
        milestones.push(FsSnapshot { a: Some(a3.clone()), b: None, c: None });
        session.unlink(root, "m5-c", 123457006, 0).unwrap();
        assert!(matches!(record_step(&mut session, &state, &mut cuts, 7, 8), SessionEvent::Unlinked { .. }));

        // Clean shutdown checkpoint + e2fsck -fn
        session.close(fa).unwrap();
        session.close(root).unwrap();
        assert!(session.checkpoint_journal(true).unwrap());
        for _ in 0..30000 {
            if session.is_idle() { break; }
            assert!(session.poll().unwrap().is_none());
            let s = state.borrow();
            cuts.push((s.stable.clone(), s.volatile.clone(), 8, 8));
        }
        assert!(session.is_idle());
        let cache = session.release().ok().unwrap();
        let _disk = cache.into_inner().ok().unwrap();
        let path = save_image(&state.borrow(), if use_fua { "m5-powercut-fua" } else { "m5-powercut-nofua" });
        let check = std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
        assert!(check.status.success(), "{} {}", String::from_utf8_lossy(&check.stdout), String::from_utf8_lossy(&check.stderr));

        // 500 seeded power-cut simulations per transport mode (1000 seeds total!).
        // Each seed selects a cut point and persists a random subset of volatile writes
        // to simulate arbitrary out-of-order SSD write-cache flushing before power loss.
        let mut rng: u64 = if use_fua { 0x9E37_79B9_7F4A_7C15 } else { 0xD1B5_4A32_D192_ED03 };
        let mut cache_results: std::collections::HashMap<u64, FsSnapshot> = std::collections::HashMap::new();
        for seed in 0..500u64 {
            let cut_idx = (next_u64(&mut rng) as usize) % cuts.len();
            let (stable, volatile, min_m, max_m) = &cuts[cut_idx];
            let mut crashed = stable.clone();
            let mode = seed % 4;
            for (&sector, data) in volatile {
                let keep = match mode {
                    0 => false,                               // drop all volatile writes
                    1 => true,                                // persist all volatile writes
                    _ => (next_u64(&mut rng) & 1) != 0,       // random subset (reordering!)
                };
                if keep {
                    persist(&mut crashed, sector, data.clone());
                }
            }
            // Fast content hash to avoid re-running identical 1024-block JBD2 replay on
            // byte-for-byte identical images while still checking every single seed's bounds.
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for (&sec, bytes) in &crashed {
                h ^= sec;
                h = h.wrapping_mul(0x0100_0000_01b3);
                h ^= bytes.len() as u64;
                h = h.wrapping_mul(0x0100_0000_01b3);
                for chunk in bytes.chunks(64) {
                    h ^= u64::from(crc(!0, chunk));
                    h = h.wrapping_mul(0x0100_0000_01b3);
                }
            }
            let recovered = cache_results.entry(h).or_insert_with(|| inspect_recovered(crashed)).clone();
            let matched = milestones[*min_m..=*max_m].iter().any(|m| m == &recovered);
            assert!(
                matched,
                "PowerCut seed={seed} fua={use_fua} cut={cut_idx} expected milestone in [{min_m}..={max_m}], got a={:?} b={:?} c={:?}",
                recovered.a.as_ref().map(|v| v.len()),
                recovered.b.as_ref().map(|v| v.len()),
                recovered.c.as_ref().map(|v| v.len()),
            );
            total_seeds += 1;
        }
    }
    assert_eq!(total_seeds, 1000);
}

#[test]
fn m6_metadata_readahead_prefetches_inode_table_and_readdir_entries() {
    use aluminos_block::cache::Cache;
    use aluminos_ext4::{ReadMount, SessionEvent, owner::{Owner, Request}};

    let (disk, state) = setup();
    let disk = clean_disk(disk);
    let mut mount = ReadMount::start(disk).unwrap();
    let session = loop {
        if let Some(s) = mount.poll().unwrap() { break s; }
    };
    let mut session = session.into_writable().ok().unwrap();
    session.enable_lazy_checkpoint();
    session.open_directory("/").unwrap();
    let SessionEvent::Opened(root, _) = poll_event(&mut session) else { panic!("root") };
    let opts = aluminos_ext4::CreateOptions { uid: 0, gid: 0, mode: 0o100644, seconds: 123458000, nanoseconds: 0, generation: 1 };
    for i in 0..16u32 {
        session.create(root, &format!("m6-{i:02}"), opts).unwrap();
        assert!(matches!(poll_event(&mut session), SessionEvent::Created { .. }));
    }
    session.close(root).unwrap();
    assert!(session.checkpoint_journal(true).unwrap());
    for _ in 0..30000 {
        if session.is_idle() { break; }
        assert!(session.poll().unwrap().is_none());
    }
    let disk = session.release().ok().unwrap();
    let saved = state.borrow().stable.clone();
    drop(disk);

    // Remount cold over Cache<Disk> with metadata readahead enabled.
    let (cold_disk, cold_state) = setup();
    cold_state.borrow_mut().stable = saved;
    let cache = Cache::with_limits(cold_disk, 256 * 1024, 2 * 1024 * 1024).ok().unwrap();
    let mut mount = ReadMount::start(cache).unwrap();
    let session = loop {
        if let Some(s) = mount.poll().unwrap() { break s; }
    };
    let mut session = session.into_writable().ok().unwrap();
    session.enable_metadata_readahead();
    let mut owner = Owner::new(session).ok().unwrap();

    // Open root & read directory -> triggers readdir-ahead of the 32-block inode table chunk!
    let open_id = owner.submit(Request::Open { path: "/".into(), kind: aluminos_ext4::OpenKind::Directory, follow: true }).ok().unwrap();
    let root = loop {
        owner.poll();
        if let Some((id, res)) = owner.take() {
            assert_eq!(id, open_id);
            let SessionEvent::Opened(f, _) = res.unwrap() else { panic!() };
            break f;
        }
    };
    let rd_id = owner.submit(Request::ReadDirectory { file: root, cursor: None }).ok().unwrap();
    let mut replied = false;
    for _ in 0..20000 {
        owner.poll();
        if let Some((id, res)) = owner.take() {
            assert_eq!(id, rd_id);
            assert!(matches!(res.unwrap(), SessionEvent::Directory { .. }));
            replied = true;
        }
        if replied && !owner.has_background_reads() {
            break;
        }
    }
    assert!(replied && !owner.has_background_reads());
    // Verify a multi-block (>8 sectors) speculative inode-table prefetch actually ran!
    assert!(
        cold_state.borrow().read_counts.iter().any(|&sectors| sectors > 8),
        "expected multi-block inode-table prefetch, saw {:?}",
        cold_state.borrow().read_counts
    );

    // Now stat all 16 created files: inode table blocks are ALREADY in Cache::clean!
    let reads_before = cold_state.borrow().read_completions;
    for i in 0..16u32 {
        let req = owner.submit(Request::RelativeMetadata { parent: root, path: format!("m6-{i:02}"), follow: false }).ok().unwrap();
        loop {
            owner.poll();
            if let Some((id, res)) = owner.take() {
                assert_eq!(id, req);
                assert!(matches!(res.unwrap(), SessionEvent::Metadata(_)));
                break;
            }
        }
    }
    for _ in 0..10000 {
        if !owner.has_background_reads() { break; }
        owner.poll();
    }
    let reads_after = cold_state.borrow().read_completions;
    // At most 2 reads (e.g. inode bitmap / group desc if not yet cached), NEVER 16 inode-table reads!
    assert!(
        reads_after - reads_before <= 4,
        "expected cached inode-table hits after readdir-ahead, got {} device reads",
        reads_after - reads_before
    );
    let mut session = owner.into_session().ok().unwrap();
    session.close(root).unwrap();
    let cache = session.release().ok().unwrap();
    assert!(cache.into_inner().is_ok());
}

#[test]
fn m6_random_read_cancels_only_target_inode_and_reports_ra_stats() {
    use aluminos_ext4::{ReadSession, SessionEvent, owner::{Owner, Request}};

    let (disk, state, expected) = contiguous_regular_file_size(256 * 1024);
    let (session, file) = ReadSession::from_handle(open_named(disk, "/batch-data")).unwrap();
    let mut owner = Owner::new(session.into_writable().ok().unwrap()).ok().unwrap();

    // Sequential reads 0..4096 then 4096..8192 -> issues 64 KiB RA and consumes part of it.
    for off in [0u64, 4096, 8192] {
        let id = owner.submit(Request::Read { file, offset: off, length: 4096 }).ok().unwrap();
        loop {
            owner.poll();
            if let Some((done, res)) = owner.take() {
                assert_eq!(done, id);
                let SessionEvent::Read(bytes) = res.unwrap() else { panic!() };
                assert_eq!(bytes.as_ref(), &expected[off as usize..off as usize + 4096]);
                break;
            }
        }
    }
    let stats = owner.read_stats();
    assert!(stats.ra_issued_pages > 0, "expected speculative readahead pages issued");
    assert!(stats.ra_consumed_pages > 0, "expected sequential readahead pages consumed");

    // Non-sequential jump to 192 KiB -> resets sequential state and cancels unsent RA for this inode.
    state.borrow_mut().read_depth = 1;
    let jump = owner.submit(Request::Read { file, offset: 192 * 1024, length: 4096 }).ok().unwrap();
    loop {
        owner.poll();
        if let Some((done, res)) = owner.take() {
            assert_eq!(done, jump);
            let SessionEvent::Read(bytes) = res.unwrap() else { panic!() };
            assert_eq!(bytes.as_ref(), &expected[192 * 1024..192 * 1024 + 4096]);
            break;
        }
    }
    for _ in 0..10000 {
        if !owner.has_background_reads() { break; }
        assert!(!owner.poll());
    }
    let mut session = owner.into_session().ok().unwrap();
    session.close(file).unwrap();
    assert!(session.release().is_ok());
}

#[test]
fn t1_write_batch_multi_run_commits_in_single_jbd2_transaction() {
    use aluminos_block::cache::Cache;
    use aluminos_ext4::{
        CreateOptions, ReadMount, SessionEvent,
        owner::{Owner, Request as OwnerRequest, WriteBatchEntry, WriteRun},
    };

    for use_fua in [true, false] {
        let (disk, state) = setup();
        let disk = clean_disk(disk);
        state.borrow_mut().fua = use_fua;
        let cache = Cache::new(disk, 256 * 1024).ok().unwrap();
        let mut mount = ReadMount::start(cache).unwrap();
        let session = loop {
            if let Some(s) = mount.poll().unwrap() { break s; }
        };
        let mut session = session.into_writable().ok().unwrap();
        session.enable_lazy_checkpoint();
        let mut owner = Owner::new(session).ok().unwrap();

        let drive = |owner: &mut Owner<Cache<Disk>>, req: OwnerRequest| -> SessionEvent {
            let id = owner.submit(req).ok().unwrap();
            for _ in 0..30000 {
                owner.poll();
                if let Some((done, res)) = owner.take() {
                    assert_eq!(done, id);
                    return res.unwrap();
                }
            }
            panic!("owner request timeout");
        };

        let SessionEvent::Opened(root, _) = drive(
            &mut owner,
            OwnerRequest::Open { path: "/".into(), kind: aluminos_ext4::OpenKind::Directory, follow: true },
        ) else { panic!("root") };

        let opts = CreateOptions { uid: 0, gid: 0, mode: 0o100644, seconds: 123459000, nanoseconds: 0, generation: 1 };
        let SessionEvent::Opened(file, _) = drive(
            &mut owner,
            OwnerRequest::CreateOpen { directory: root, name: "t1-batch".into(), options: opts },
        ) else { panic!("create_open") };

        // 8 scattered runs (including same-block runs, partial blocks, whole blocks, and sparse gaps)
        // plus a sparse min_size tail extension — all in ONE JBD2 transaction!
        let runs = vec![
            WriteRun { offset: 0, bytes: vec![0x11; 100].into() },
            WriteRun { offset: 200, bytes: vec![0x22; 150].into() },
            WriteRun { offset: 4096, bytes: vec![0x33; 4096].into() },
            WriteRun { offset: 12288, bytes: vec![0x44; 512].into() },
            WriteRun { offset: 20480, bytes: vec![0x55; 8192].into() },
            WriteRun { offset: 32768, bytes: vec![0x66; 700].into() },
            WriteRun { offset: 40960, bytes: vec![0x77; 4096].into() },
            WriteRun { offset: 49152, bytes: vec![0x88; 300].into() },
        ];
        let total_run_bytes: usize = runs.iter().map(|r| r.bytes.len()).sum();
        let min_size = 56000u64;
        let mut expected = vec![0u8; min_size as usize];
        for r in &runs {
            expected[r.offset as usize..r.offset as usize + r.bytes.len()].copy_from_slice(&r.bytes);
        }

        let flushes_before = state.borrow().flushes;
        let fua_before = state.borrow().fua_writes;

        let ev = drive(
            &mut owner,
            OwnerRequest::WriteBatch {
                entries: vec![WriteBatchEntry { file, runs, min_size: Some(min_size) }],
                seconds: 123459001,
                nanos: 123,
            },
        );
        assert!(matches!(ev, SessionEvent::WrittenBatch { bytes } if bytes == total_run_bytes));

        let flushes_delta = state.borrow().flushes - flushes_before;
        let fua_delta = state.borrow().fua_writes - fua_before;
        if use_fua {
            assert_eq!(flushes_delta, 1, "FUA multi-run WriteBatch must use 1 FLUSH, got {flushes_delta}");
            assert_eq!(fua_delta, 1, "FUA multi-run WriteBatch must use 1 FUA, got {fua_delta}");
        } else {
            assert_eq!(flushes_delta, 2, "non-FUA multi-run WriteBatch must use 2 FLUSHes, got {flushes_delta}");
            assert_eq!(fua_delta, 0);
        }

        // Verify metadata size and exact byte-for-byte contents including sparse gaps & tail!
        let SessionEvent::Metadata(meta) = drive(&mut owner, OwnerRequest::Metadata(file)) else { panic!() };
        assert_eq!(meta.size, min_size);
        let SessionEvent::Read(actual) = drive(
            &mut owner,
            OwnerRequest::Read { file, offset: 0, length: min_size as usize },
        ) else { panic!() };
        assert_eq!(actual.as_ref(), expected.as_slice());

        assert!(matches!(drive(&mut owner, OwnerRequest::Close(file)), SessionEvent::Closed(_)));
        assert!(matches!(drive(&mut owner, OwnerRequest::Close(root)), SessionEvent::Closed(_)));
        assert!(owner.begin_checkpoint(true).unwrap());
        for _ in 0..30000 {
            if !owner.has_background_work() && !owner.has_uncheckpointed_journal() { break; }
            owner.poll();
        }
        let session = owner.into_session().ok().unwrap();
        let cache = session.release().ok().unwrap();
        let _disk = cache.into_inner().ok().unwrap();
        let path = save_image(&state.borrow(), if use_fua { "t1-batch-fua" } else { "t1-batch-nofua" });
        let check = std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
        assert!(check.status.success(), "{} {}", String::from_utf8_lossy(&check.stdout), String::from_utf8_lossy(&check.stderr));
    }
}

#[test]
fn t1_owner_coalesces_concurrent_writes_across_multiple_inodes_in_one_tx() {
    use aluminos_block::cache::Cache;
    use aluminos_ext4::{
        CreateOptions, ReadMount, SessionEvent,
        owner::{Owner, Request as OwnerRequest},
    };

    for use_fua in [true, false] {
        let (disk, state) = setup();
        let disk = clean_disk(disk);
        state.borrow_mut().fua = use_fua;
        let cache = Cache::new(disk, 256 * 1024).ok().unwrap();
        let mut mount = ReadMount::start(cache).unwrap();
        let session = loop {
            if let Some(s) = mount.poll().unwrap() { break s; }
        };
        let mut session = session.into_writable().ok().unwrap();
        session.enable_lazy_checkpoint();
        let mut owner = Owner::new(session).ok().unwrap();

        let drive = |owner: &mut Owner<Cache<Disk>>, req: OwnerRequest| -> SessionEvent {
            let id = owner.submit(req).ok().unwrap();
            for _ in 0..30000 {
                owner.poll();
                if let Some((done, res)) = owner.take() {
                    assert_eq!(done, id);
                    return res.unwrap();
                }
            }
            panic!("owner request timeout");
        };

        let SessionEvent::Opened(root, _) = drive(
            &mut owner,
            OwnerRequest::Open { path: "/".into(), kind: aluminos_ext4::OpenKind::Directory, follow: true },
        ) else { panic!("root") };

        let opts = CreateOptions { uid: 0, gid: 0, mode: 0o100644, seconds: 123459100, nanoseconds: 0, generation: 1 };
        let mut files = Vec::new();
        for i in 0..4u32 {
            let SessionEvent::Opened(f, _) = drive(
                &mut owner,
                OwnerRequest::CreateOpen { directory: root, name: format!("t1-coal-{i}"), options: opts },
            ) else { panic!() };
            files.push(f);
        }

        // Queue 6 concurrent writes across all 4 inodes (including sequential appends on files[0]!)
        // BEFORE polling Owner -> Owner coalesces all 6 into ONE JBD2 group commit!
        let flushes_before = state.borrow().flushes;
        let fua_before = state.borrow().fua_writes;

        let id0 = owner.submit(OwnerRequest::Write { file: files[0], offset: Some(0), bytes: vec![0xA1; 4096], seconds: 123459101, nanos: 1 }).ok().unwrap();
        let id1 = owner.submit(OwnerRequest::Write { file: files[1], offset: Some(0), bytes: vec![0xB2; 4096], seconds: 123459101, nanos: 2 }).ok().unwrap();
        let id2 = owner.submit(OwnerRequest::Write { file: files[0], offset: None, bytes: vec![0xA2; 2048], seconds: 123459101, nanos: 3 }).ok().unwrap();
        let id3 = owner.submit(OwnerRequest::Write { file: files[2], offset: Some(512), bytes: vec![0xC3; 1024], seconds: 123459101, nanos: 4 }).ok().unwrap();
        let id4 = owner.submit(OwnerRequest::Write { file: files[3], offset: Some(0), bytes: vec![0xD4; 8192], seconds: 123459101, nanos: 5 }).ok().unwrap();
        let id5 = owner.submit(OwnerRequest::Write { file: files[0], offset: None, bytes: vec![0xA3; 512], seconds: 123459101, nanos: 6 }).ok().unwrap();

        let expected_replies = [
            (id0, files[0], 4096usize, 4096u64),
            (id1, files[1], 4096usize, 4096u64),
            (id2, files[0], 2048usize, 6144u64),
            (id3, files[2], 1024usize, 1536u64),
            (id4, files[3], 8192usize, 8192u64),
            (id5, files[0], 512usize, 6656u64),
        ];
        let mut got = Vec::new();
        for _ in 0..50000 {
            owner.poll();
            while let Some((done, res)) = owner.take() {
                let SessionEvent::Written { file, bytes, next } = res.unwrap() else { panic!("expected Written") };
                got.push((done, file, bytes, next));
            }
            if got.len() == expected_replies.len() {
                break;
            }
        }
        assert_eq!(got, expected_replies);

        let flushes_delta = state.borrow().flushes - flushes_before;
        let fua_delta = state.borrow().fua_writes - fua_before;
        if use_fua {
            assert_eq!(flushes_delta, 1, "6 coalesced writes (FUA) must commit with 1 FLUSH, got {flushes_delta}");
            assert_eq!(fua_delta, 1, "6 coalesced writes (FUA) must commit with 1 FUA, got {fua_delta}");
        } else {
            assert_eq!(flushes_delta, 2, "6 coalesced writes (non-FUA) must commit with 2 FLUSHes, got {flushes_delta}");
            assert_eq!(fua_delta, 0);
        }

        // Verify all 4 files have exact contents!
        let mut exp0 = vec![0xA1; 4096];
        exp0.extend_from_slice(&[0xA2; 2048]);
        exp0.extend_from_slice(&[0xA3; 512]);
        let mut exp2 = vec![0u8; 512];
        exp2.extend_from_slice(&[0xC3; 1024]);
        let expected_files = [exp0, vec![0xB2; 4096], exp2, vec![0xD4; 8192]];
        for (f, exp) in files.iter().zip(expected_files.iter()) {
            let SessionEvent::Read(actual) = drive(&mut owner, OwnerRequest::Read { file: *f, offset: 0, length: exp.len() }) else { panic!() };
            assert_eq!(actual.as_ref(), exp.as_slice());
            assert!(matches!(drive(&mut owner, OwnerRequest::Close(*f)), SessionEvent::Closed(_)));
        }
        assert!(matches!(drive(&mut owner, OwnerRequest::Close(root)), SessionEvent::Closed(_)));
        assert!(owner.begin_checkpoint(true).unwrap());
        for _ in 0..30000 {
            if !owner.has_background_work() && !owner.has_uncheckpointed_journal() { break; }
            owner.poll();
        }
        let session = owner.into_session().ok().unwrap();
        let cache = session.release().ok().unwrap();
        let _disk = cache.into_inner().ok().unwrap();
        let path = save_image(&state.borrow(), if use_fua { "t1-coal-fua" } else { "t1-coal-nofua" });
        let check = std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
        assert!(check.status.success(), "{} {}", String::from_utf8_lossy(&check.stdout), String::from_utf8_lossy(&check.stderr));
    }
}

#[test]
fn t1_group_commit_power_cut_atomicity_fua_and_nofua() {
    use aluminos_block::cache::Cache;
    use aluminos_ext4::{
        CreateOptions, ReadMount, SessionEvent,
        owner::{WriteBatchEntry, WriteRun},
    };

    fn next_u64(state: &mut u64) -> u64 {
        let mut x = *state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        *state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct GroupSnap {
        a: Option<Vec<u8>>,
        b: Option<Vec<u8>>,
        c: Option<Vec<u8>>,
    }

    fn read_optional(session: &mut aluminos_ext4::ReadSession<Disk>, path: &str) -> Option<Vec<u8>> {
        session.open_path(path).unwrap();
        let opened = loop {
            match session.poll() {
                Ok(None) => {}
                Ok(Some(SessionEvent::Opened(id, meta))) => break Some((id, meta.size as usize)),
                Err(Error::NotFound) => break None,
                Err(e) => panic!("unexpected open {path}: {e:?}"),
                Ok(Some(_)) => panic!("unexpected event opening {path}"),
            }
        };
        let (id, len) = opened?;
        let mut out = Vec::with_capacity(len);
        let mut off = 0u64;
        while out.len() < len {
            let want = (len - out.len()).min(65536);
            session.read_at(id, off, want).unwrap();
            let SessionEvent::Read(chunk) = poll_event(session) else { panic!("read") };
            out.extend_from_slice(&chunk);
            off += chunk.len() as u64;
        }
        session.close(id).unwrap();
        Some(out)
    }

    fn inspect_recovered(stable: BTreeMap<u64, Vec<u8>>) -> GroupSnap {
        let disk = fresh_stable(stable);
        let disk = aluminos_ext4::recover_for_mount(disk, |_| Ok(())).expect("recover_for_mount");
        let mut mount = ReadMount::start(disk).expect("ReadMount after recovery");
        let mut session = loop {
            if let Some(s) = mount.poll().expect("mount poll") { break s; }
        };
        let snap = GroupSnap {
            a: read_optional(&mut session, "/t1-a"),
            b: read_optional(&mut session, "/t1-b"),
            c: read_optional(&mut session, "/t1-c"),
        };
        let _ = session.release().ok().expect("release read session");
        snap
    }

    for use_fua in [true, false] {
        let (disk, state) = setup();
        let disk = clean_disk(disk);
        state.borrow_mut().fua = use_fua;
        let cache = Cache::new(disk, 256 * 1024).ok().unwrap();
        let mut mount = ReadMount::start(cache).unwrap();
        let session = loop {
            if let Some(s) = mount.poll().unwrap() { break s; }
        };
        let mut session = session.into_writable().ok().unwrap();
        session.enable_lazy_checkpoint();

        session.open_directory("/").unwrap();
        let SessionEvent::Opened(root, _) = poll_event(&mut session) else { panic!() };
        let opts = CreateOptions { uid: 0, gid: 0, mode: 0o100644, seconds: 123459200, nanoseconds: 0, generation: 1 };

        let mut milestones: Vec<GroupSnap> = vec![GroupSnap { a: None, b: None, c: None }];
        let mut cuts: Vec<(BTreeMap<u64, Vec<u8>>, BTreeMap<u64, Vec<u8>>, usize, usize)> = Vec::new();

        let record_step = |session: &mut aluminos_ext4::WriteSession<Cache<Disk>>,
                           state: &Rc<RefCell<State>>,
                           cuts: &mut Vec<(BTreeMap<u64, Vec<u8>>, BTreeMap<u64, Vec<u8>>, usize, usize)>,
                           prev_idx: usize,
                           next_idx: usize| -> SessionEvent {
            for _ in 0..40000 {
                let done = session.poll().unwrap();
                let s = state.borrow();
                let ack = done.is_some();
                cuts.push((
                    s.stable.clone(),
                    s.volatile.clone(),
                    if ack { next_idx } else { prev_idx },
                    next_idx,
                ));
                if let Some(ev) = done {
                    return ev;
                }
            }
            panic!("op timeout");
        };

        // Create 3 files: t1-a, t1-b, t1-c
        milestones.push(GroupSnap { a: Some(vec![]), b: None, c: None });
        session.create(root, "t1-a", opts).unwrap();
        let SessionEvent::Created { inode: ino_a, .. } = record_step(&mut session, &state, &mut cuts, 0, 1) else { panic!() };
        session.open_inode(ino_a).unwrap();
        let SessionEvent::Opened(fa, _) = poll_event(&mut session) else { panic!() };

        milestones.push(GroupSnap { a: Some(vec![]), b: Some(vec![]), c: None });
        session.create(root, "t1-b", opts).unwrap();
        let SessionEvent::Created { inode: ino_b, .. } = record_step(&mut session, &state, &mut cuts, 1, 2) else { panic!() };
        session.open_inode(ino_b).unwrap();
        let SessionEvent::Opened(fb, _) = poll_event(&mut session) else { panic!() };

        milestones.push(GroupSnap { a: Some(vec![]), b: Some(vec![]), c: Some(vec![]) });
        session.create(root, "t1-c", opts).unwrap();
        let SessionEvent::Created { inode: ino_c, .. } = record_step(&mut session, &state, &mut cuts, 2, 3) else { panic!() };
        session.open_inode(ino_c).unwrap();
        let SessionEvent::Opened(fc, _) = poll_event(&mut session) else { panic!() };

        // Group Commit 1 (small full-data journaled <= 8 blocks): atomically update all 3 inodes!
        let a1 = vec![0x31u8; 4096];
        let mut b1 = vec![0u8; 8192];
        b1[..512].fill(0x41);
        b1[4096..4608].fill(0x42);
        let c1 = vec![0x51u8; 2048];
        milestones.push(GroupSnap { a: Some(a1.clone()), b: Some(b1.clone()), c: Some(c1.clone()) });
        session.write_batch(
            vec![
                WriteBatchEntry { file: fa, runs: vec![WriteRun { offset: 0, bytes: a1.clone().into() }], min_size: None },
                WriteBatchEntry {
                    file: fb,
                    runs: vec![
                        WriteRun { offset: 0, bytes: vec![0x41; 512].into() },
                        WriteRun { offset: 4096, bytes: vec![0x42; 512].into() },
                    ],
                    min_size: Some(8192),
                },
                WriteBatchEntry { file: fc, runs: vec![WriteRun { offset: 0, bytes: c1.clone().into() }], min_size: None },
            ],
            123459201,
            0,
        ).unwrap();
        assert!(matches!(record_step(&mut session, &state, &mut cuts, 3, 4), SessionEvent::WrittenBatch { .. }));

        // Group Commit 2 (large data=ordered > 8 blocks across 3 inodes): atomically overwrite & extend!
        let mut a2 = a1.clone();
        a2.resize(36864, 0);
        a2[4096..20480].fill(0x71);
        a2[28672..36864].fill(0x72);
        let mut b2 = b1.clone();
        b2.resize(20480, 0);
        b2[8192..20480].fill(0x81);
        let mut c2 = c1.clone();
        c2[512..1024].fill(0x91);
        milestones.push(GroupSnap { a: Some(a2.clone()), b: Some(b2.clone()), c: Some(c2.clone()) });
        session.write_batch(
            vec![
                WriteBatchEntry {
                    file: fa,
                    runs: vec![
                        WriteRun { offset: 4096, bytes: vec![0x71; 16384].into() },
                        WriteRun { offset: 28672, bytes: vec![0x72; 8192].into() },
                    ],
                    min_size: None,
                },
                WriteBatchEntry { file: fb, runs: vec![WriteRun { offset: 8192, bytes: vec![0x81; 12288].into() }], min_size: None },
                WriteBatchEntry { file: fc, runs: vec![WriteRun { offset: 512, bytes: vec![0x91; 512].into() }], min_size: None },
            ],
            123459202,
            0,
        ).unwrap();
        assert!(matches!(record_step(&mut session, &state, &mut cuts, 4, 5), SessionEvent::WrittenBatch { .. }));

        session.close(fa).unwrap();
        session.close(fb).unwrap();
        session.close(fc).unwrap();
        session.close(root).unwrap();
        assert!(session.checkpoint_journal(true).unwrap());
        for _ in 0..30000 {
            if session.is_idle() { break; }
            assert!(session.poll().unwrap().is_none());
            let s = state.borrow();
            cuts.push((s.stable.clone(), s.volatile.clone(), 5, 5));
        }
        assert!(session.is_idle());
        let cache = session.release().ok().unwrap();
        let _disk = cache.into_inner().ok().unwrap();
        let path = save_image(&state.borrow(), if use_fua { "t1-group-pc-fua" } else { "t1-group-pc-nofua" });
        let check = std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
        assert!(check.status.success(), "{} {}", String::from_utf8_lossy(&check.stdout), String::from_utf8_lossy(&check.stderr));

        // 200 seeded power-cut simulations per transport mode (400 total).
        // Every cut must recover to an EXACT atomic multi-inode milestone — never a torn half-batch!
        let mut rng: u64 = if use_fua { 0xCAFE_BABE_1234_5678 } else { 0xFEED_FACE_8765_4321 };
        let mut cache_results: std::collections::HashMap<u64, GroupSnap> = std::collections::HashMap::new();
        for seed in 0..200u64 {
            let cut_idx = (next_u64(&mut rng) as usize) % cuts.len();
            let (stable, volatile, min_m, max_m) = &cuts[cut_idx];
            let mut crashed = stable.clone();
            let mode = seed % 4;
            for (&sector, data) in volatile {
                let keep = match mode {
                    0 => false,
                    1 => true,
                    _ => (next_u64(&mut rng) & 1) != 0,
                };
                if keep {
                    persist(&mut crashed, sector, data.clone());
                }
            }
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for (&sec, bytes) in &crashed {
                h ^= sec;
                h = h.wrapping_mul(0x0100_0000_01b3);
                h ^= bytes.len() as u64;
                h = h.wrapping_mul(0x0100_0000_01b3);
                for chunk in bytes.chunks(64) {
                    h ^= u64::from(crc(!0, chunk));
                    h = h.wrapping_mul(0x0100_0000_01b3);
                }
            }
            let recovered = cache_results.entry(h).or_insert_with(|| inspect_recovered(crashed)).clone();
            let matched = milestones[*min_m..=*max_m].iter().any(|m| m == &recovered);
            assert!(
                matched,
                "T1 GroupCommit PowerCut seed={seed} fua={use_fua} cut={cut_idx} expected [{min_m}..={max_m}], got a={:?} b={:?} c={:?}",
                recovered.a.as_ref().map(|v| v.len()),
                recovered.b.as_ref().map(|v| v.len()),
                recovered.c.as_ref().map(|v| v.len()),
            );
        }
    }
}

#[test]
fn compound_transactions_batch_metadata_and_recover_cleanly() {
    use aluminos_block::cache::Cache;
    use aluminos_ext4::{
        CreateOptions, ReadMount, SessionEvent,
        mailbox::{Mailbox, Worker},
        owner::{MAX_PAYLOAD_BYTES, Owner, Request},
    };

    let (disk, state) = setup();
    let disk = clean_disk(disk);
    state.borrow_mut().fua = true;
    let cache = Cache::new(disk, 256 * 1024).ok().unwrap();
    let mut mount = ReadMount::start(cache).unwrap();
    let session = loop {
        if let Some(s) = mount.poll().unwrap() { break s; }
    };
    let mut session = session.into_writable().ok().unwrap();
    session.enable_compound_transactions();

    let mut owner = Owner::new(session).ok().unwrap();
    let mut worker = Worker::new(owner).ok().unwrap();
    let mut mailbox = Mailbox::new().unwrap();

    let call_req = |mailbox: &mut Mailbox, worker: &mut Worker<Cache<Disk>>, req: Request| -> SessionEvent {
        let ticket = mailbox.submit(req).ok().expect("mailbox submit");
        let sub = mailbox.dispatch().expect("dispatch");
        worker.accept(sub).ok().expect("worker accept");
        for _ in 0..100_000 {
            if let Some(reply) = worker.poll() {
                mailbox.publish(reply).ok().expect("publish");
                if let Some(res) = mailbox.take(ticket).unwrap() {
                    return res.expect("ext4 request succeeded");
                }
            }
        }
        panic!("worker call timeout");
    };

    let SessionEvent::Opened(root, _) = call_req(&mut mailbox, &mut worker, Request::Open {
        path: String::from("/"),
        kind: aluminos_ext4::OpenKind::Directory,
        follow: true,
    }) else { panic!() };

    let dir_opts = CreateOptions {
        uid: 0, gid: 0, mode: 0o040755, seconds: 123460000, nanoseconds: 0, generation: 1,
    };
    let file_opts = CreateOptions {
        uid: 0, gid: 0, mode: 0o100644, seconds: 123460000, nanoseconds: 0, generation: 2,
    };

    assert!(matches!(
        call_req(&mut mailbox, &mut worker, Request::Create { directory: root, name: String::from("cmp"), options: dir_opts }),
        SessionEvent::Created { .. }
    ));
    let SessionEvent::Opened(dir, _) = call_req(&mut mailbox, &mut worker, Request::Open {
        path: String::from("/cmp"),
        kind: aluminos_ext4::OpenKind::Directory,
        follow: true,
    }) else { panic!() };

    // Create 50 files + write 512 bytes to each -> 100 mutations!
    for i in 0..50u32 {
        let name = format!("f{i}.dat");
        let SessionEvent::Opened(f, _) = call_req(&mut mailbox, &mut worker, Request::CreateOpen {
            directory: dir,
            name,
            options: file_opts,
        }) else { panic!() };
        let payload = vec![(i as u8).wrapping_add(0x20); 512];
        assert!(matches!(
            call_req(&mut mailbox, &mut worker, Request::Write { file: f, offset: Some(0), bytes: payload, seconds: 123460001, nanos: 0 }),
            SessionEvent::Written { bytes: 512, .. }
        ));
        assert!(matches!(call_req(&mut mailbox, &mut worker, Request::Close(f)), SessionEvent::Closed(_)));
    }

    // Verify all 50 files read back coherently through the Mux overlay before fsync!
    for i in 0..50u32 {
        let path = format!("/cmp/f{i}.dat");
        let SessionEvent::Opened(f, meta) = call_req(&mut mailbox, &mut worker, Request::Open {
            path,
            kind: aluminos_ext4::OpenKind::Regular,
            follow: true,
        }) else { panic!() };
        assert_eq!(meta.size, 512);
        let SessionEvent::Read(bytes) = call_req(&mut mailbox, &mut worker, Request::Read { file: f, offset: 0, length: 512 }) else { panic!() };
        assert_eq!(bytes.len(), 512);
        assert!(bytes.iter().all(|&b| b == (i as u8).wrapping_add(0x20)));
        assert!(matches!(call_req(&mut mailbox, &mut worker, Request::Close(f)), SessionEvent::Closed(_)));
    }

    // Unlink first 25 files.
    for i in 0..25u32 {
        let name = format!("f{i}.dat");
        assert!(matches!(
            call_req(&mut mailbox, &mut worker, Request::Remove { directory: dir, name, directory_entry: false, seconds: 123460002, nanos: 0 }),
            SessionEvent::Unlinked { .. }
        ));
    }

    let flushes_before_sync = state.borrow().flushes;
    // 126 mutations (1 mkdir + 50 create + 50 write + 25 unlink) must batch into
    // far fewer hardware flushes than 1 per mutation!
    assert!(
        flushes_before_sync <= 12,
        "compound transactions failed to batch: flushes_before_sync={flushes_before_sync}"
    );

    // Explicit fsync commits pending compound transaction durably.
    assert!(matches!(call_req(&mut mailbox, &mut worker, Request::Sync { file: dir, data_only: false }), SessionEvent::Synced(_)));

    // Verify Worker::submit_internal coexists with a full client Mailbox payload without Io(Resources).
    let SessionEvent::Opened(f25, _) = call_req(&mut mailbox, &mut worker, Request::Open {
        path: String::from("/cmp/f25.dat"),
        kind: aluminos_ext4::OpenKind::Regular,
        follow: true,
    }) else { panic!() };
    let mut big_buf = Vec::new();
    big_buf.try_reserve_exact(4096).unwrap();
    big_buf.resize(4096, 0xAB);
    worker
        .submit_internal(Request::Write {
            file: f25,
            offset: Some(0),
            bytes: big_buf,
            seconds: 123460003,
            nanos: 0,
        })
        .ok()
        .expect("submit_internal");
    // Fill Mailbox up to MAX_REQUESTS / MAX_PAYLOAD_BYTES with client requests while internal is active.
    let mut client_tickets = Vec::new();
    let per_req = aluminos_ext4::MAX_READ_BYTES;
    let read_slots = (MAX_PAYLOAD_BYTES / per_req).min(aluminos_ext4::owner::MAX_REQUESTS);
    for _ in 0..read_slots {
        let t = mailbox
            .submit(Request::Read { file: f25, offset: 0, length: per_req })
            .ok()
            .expect("client mailbox submit at full capacity");
        let sub = mailbox.dispatch().expect("dispatch");
        worker.accept(sub).ok().expect("worker accept with internal active");
        client_tickets.push(t);
    }
    let mut internal_done = false;
    let mut clients_done = 0usize;
    for _ in 0..200_000 {
        if let Some(reply) = worker.poll() {
            mailbox.publish(reply).ok().expect("publish");
        }
        if !internal_done {
            if let Some(res) = worker.take_internal() {
                assert!(matches!(res, Ok(SessionEvent::Written { bytes: 4096, .. })));
                internal_done = true;
            }
        }
        for &t in &client_tickets {
            if let Ok(Some(res)) = mailbox.take(t) {
                let ev = res.expect("client read must not fail with Io(Resources)");
                assert!(matches!(ev, SessionEvent::Read(ref b) if b.len() == 4096));
                clients_done += 1;
            }
        }
        if internal_done && clients_done == client_tickets.len() {
            break;
        }
    }
    assert!(internal_done && clients_done == client_tickets.len());

    assert!(matches!(call_req(&mut mailbox, &mut worker, Request::Close(f25)), SessionEvent::Closed(_)));
    assert!(matches!(call_req(&mut mailbox, &mut worker, Request::Close(dir)), SessionEvent::Closed(_)));
    assert!(matches!(call_req(&mut mailbox, &mut worker, Request::Close(root)), SessionEvent::Closed(_)));

    // Clean unmount checkpoint + e2fsck -fn!
    owner = worker.into_owner().ok().expect("into_owner");
    assert!(owner.begin_checkpoint(true).unwrap());
    for _ in 0..100_000 {
        if !owner.checkpoint_active() { break; }
        let _ = owner.poll();
    }
    assert!(!owner.checkpoint_active());
    let session = owner.into_session().ok().expect("into_session");
    let cache = session.release().ok().expect("release");
    let _disk = cache.into_inner().ok().expect("into_inner");
    let path = save_image(&state.borrow(), "compound-tx-clean");
    let check = std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
    assert!(
        check.status.success(),
        "e2fsck failed: {} {}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn compound_tx_ring_checkpoint_and_multi_inode_batch_stay_coherent() {
    use aluminos_block::cache::Cache;
    use aluminos_ext4::{
        CreateOptions, ReadMount, SessionEvent,
        mailbox::{Mailbox, Worker},
        owner::{Owner, Request, WriteBatchEntry, WriteRun},
    };

    let (disk, state) = setup();
    let disk = clean_disk(disk);
    state.borrow_mut().fua = true;
    let cache = Cache::new(disk, 256 * 1024).ok().unwrap();
    let mut mount = ReadMount::start(cache).unwrap();
    let session = loop {
        if let Some(s) = mount.poll().unwrap() { break s; }
    };
    let mut session = session.into_writable().ok().unwrap();
    session.enable_compound_transactions();

    let mut owner = Owner::new(session).ok().unwrap();
    let mut worker = Worker::new(owner).ok().unwrap();
    let mut mailbox = Mailbox::new().unwrap();

    let call_req = |mailbox: &mut Mailbox, worker: &mut Worker<Cache<Disk>>, req: Request| -> SessionEvent {
        let ticket = mailbox.submit(req).ok().expect("mailbox submit");
        let sub = mailbox.dispatch().expect("dispatch");
        worker.accept(sub).ok().expect("worker accept");
        for _ in 0..200_000 {
            if let Some(reply) = worker.poll() {
                mailbox.publish(reply).ok().expect("publish");
                if let Some(res) = mailbox.take(ticket).unwrap() {
                    return res.expect("ext4 request succeeded");
                }
            }
        }
        panic!("worker call timeout");
    };

    let SessionEvent::Opened(root, _) = call_req(&mut mailbox, &mut worker, Request::Open {
        path: String::from("/"),
        kind: aluminos_ext4::OpenKind::Directory,
        follow: true,
    }) else { panic!() };

    let dir_opts = CreateOptions {
        uid: 0, gid: 0, mode: 0o040755, seconds: 123461000, nanoseconds: 0, generation: 1,
    };
    let file_opts = CreateOptions {
        uid: 0, gid: 0, mode: 0o100644, seconds: 123461000, nanoseconds: 0, generation: 2,
    };

    // Exercise >256 unique journaled blocks across multiple subdirectories,
    // mixing deferred CreateOpen/Write with multi-inode WriteBatch and Remove
    // so ring checkpoints and pending_tx flushes stay strictly ordered.
    for d in 0..10u32 {
        let dname = format!("storm_{d}");
        assert!(matches!(
            call_req(&mut mailbox, &mut worker, Request::Create {
                directory: root, name: dname.clone(), options: dir_opts,
            }),
            SessionEvent::Created { .. }
        ));
        let SessionEvent::Opened(dir, _) = call_req(&mut mailbox, &mut worker, Request::Open {
            path: format!("/{dname}"),
            kind: aluminos_ext4::OpenKind::Directory,
            follow: true,
        }) else { panic!() };

        let mut batch_files = Vec::new();
        for i in 0..32u32 {
            let fname = format!("f{i}.bin");
            let SessionEvent::Opened(f, _) = call_req(&mut mailbox, &mut worker, Request::CreateOpen {
                directory: dir, name: fname, options: file_opts,
            }) else { panic!() };
            if i < 8 {
                batch_files.push((f, i));
            } else {
                let payload = vec![((d * 31 + i) & 0xff) as u8; 4096];
                assert!(matches!(
                    call_req(&mut mailbox, &mut worker, Request::Write {
                        file: f, offset: Some(0), bytes: payload, seconds: 123461001, nanos: 0,
                    }),
                    SessionEvent::Written { bytes: 4096, .. }
                ));
                assert!(matches!(
                    call_req(&mut mailbox, &mut worker, Request::Close(f)),
                    SessionEvent::Closed(_)
                ));
            }
        }
        // Multi-inode WriteBatch while deferred pending_tx is non-empty!
        let entries: Vec<WriteBatchEntry> = batch_files.iter().map(|&(f, i)| WriteBatchEntry {
            file: f,
            runs: vec![WriteRun { offset: 0, bytes: vec![((d * 17 + i) & 0xff) as u8; 4096].into() }],
            min_size: Some(4096),
        }).collect();
        assert!(matches!(
            call_req(&mut mailbox, &mut worker, Request::WriteBatch {
                entries, seconds: 123461002, nanos: 0,
            }),
            SessionEvent::WrittenBatch { .. }
        ));
        for (f, _) in batch_files {
            assert!(matches!(
                call_req(&mut mailbox, &mut worker, Request::Close(f)),
                SessionEvent::Closed(_)
            ));
        }
        assert!(matches!(
            call_req(&mut mailbox, &mut worker, Request::Close(dir)),
            SessionEvent::Closed(_)
        ));
    }

    assert!(matches!(call_req(&mut mailbox, &mut worker, Request::Close(root)), SessionEvent::Closed(_)));
    owner = worker.into_owner().ok().expect("into_owner");
    assert!(owner.begin_checkpoint(true).unwrap());
    for _ in 0..200_000 {
        if !owner.checkpoint_active() { break; }
        let _ = owner.poll();
    }
    assert!(!owner.checkpoint_active());
    let session = owner.into_session().ok().expect("into_session");
    let cache = session.release().ok().expect("release");
    let _disk = cache.into_inner().ok().expect("into_inner");
    let path = save_image(&state.borrow(), "compound-tx-ring-storm");
    let check = std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
    assert!(
        check.status.success(),
        "e2fsck failed: {} {}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn open_or_create_path_checked_handles_clean_and_dirty_journal_states() {
    use aluminos_block::cache::Cache;
    use aluminos_ext4::{CreateOptions, OpenAccess, ReadMount, SessionEvent, owner::{Owner, Request}};
    let (disk, state) = setup();
    let disk = clean_disk(disk);
    state.borrow_mut().fua = true;
    let cache = Cache::new(disk, 256 * 1024).ok().unwrap();
    let mut mount = ReadMount::start(cache).unwrap();
    let session = loop {
        if let Some(s) = mount.poll().unwrap() { break s; }
    };
    let mut session = session.into_writable().ok().unwrap();
    session.enable_compound_transactions();
    session.open_directory("/").unwrap();
    let SessionEvent::Opened(root, _) = (loop {
        if let Some(ev) = session.poll().unwrap() { break ev; }
    }) else { panic!("root") };
    let opts = CreateOptions { uid: 0, gid: 0, ..create_options() };
    session.symlink(root, "dangling", b"no-such-target", opts).unwrap();
    let ev = loop {
        if let Some(ev) = session.poll().unwrap() { break ev; }
    };
    assert!(matches!(ev, SessionEvent::Created { .. }));
    session.close(root).unwrap();

    let mut owner = Owner::new(session).ok().unwrap();
    let access = OpenAccess { uid: 0, gid: 0, requested: 6 };
    let run = |owner: &mut Owner<_>, req: Request| -> Result<SessionEvent, Error> {
        let id = owner.submit(req).ok().unwrap();
        for _ in 0..50_000 {
            if owner.poll() {
                break;
            }
        }
        let (actual, res) = owner.take().unwrap();
        assert_eq!(actual, id);
        res
    };

    // Exercise with dirty journal first, then checkpoint back to journal == None and repeat.
    for (round, name) in [(0, "dirty-file"), (1, "post-checkpoint-file")] {
        if round == 1 {
            assert!(owner.begin_checkpoint(true).unwrap());
            for _ in 0..50_000 {
                if !owner.checkpoint_active() {
                    break;
                }
                let _ = owner.poll();
            }
            assert!(!owner.checkpoint_active());
        }
        // 1. Fresh create via direct-create fast path.
        let SessionEvent::Opened(f1, st1) = run(
            &mut owner,
            Request::OpenOrCreatePathChecked {
                parent: "/".into(),
                name: name.into(),
                create: Ok(opts),
                access,
                follow: true,
            },
        )
        .unwrap() else {
            panic!("expected Opened on create round {round}");
        };
        // 2. Existing file reopen (direct-create Exists -> fallback open_relative_checked).
        let SessionEvent::Opened(f2, st2) = run(
            &mut owner,
            Request::OpenOrCreatePathChecked {
                parent: "/".into(),
                name: name.into(),
                create: Ok(opts),
                access,
                follow: true,
            },
        )
        .unwrap() else {
            panic!("expected Opened on reopen round {round}");
        };
        assert_eq!(st1.inode, st2.inode);
        // 3. Dangling symlink must return Unsupported without modifying disk.
        let res = run(
            &mut owner,
            Request::OpenOrCreatePathChecked {
                parent: "/".into(),
                name: "dangling".into(),
                create: Ok(opts),
                access,
                follow: true,
            },
        );
        assert!(matches!(res, Err(Error::Unsupported)), "round {round}");
        assert!(matches!(run(&mut owner, Request::Close(f1)), Ok(SessionEvent::Closed(_))));
        assert!(matches!(run(&mut owner, Request::Close(f2)), Ok(SessionEvent::Closed(_))));
        assert!(!owner.failed());
    }

    assert!(owner.begin_checkpoint(true).unwrap());
    for _ in 0..50_000 {
        if !owner.checkpoint_active() {
            break;
        }
        let _ = owner.poll();
    }
    assert!(!owner.checkpoint_active());
    let session = owner.into_session().ok().unwrap();
    let cache = session.release().ok().unwrap();
    let _disk = cache.into_inner().ok().unwrap();
    let path = save_image(&state.borrow(), "open-or-create-path-states");
    let check = std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
    assert!(check.status.success(), "{:?}", check);
}

#[test]
fn inode_reuse_from_regular_file_to_directory_invalidates_lookup_cache() {
    use aluminos_block::cache::Cache;
    use aluminos_ext4::{CreateOptions, OpenAccess, ReadMount, SessionEvent, owner::{Owner, Request}};
    let (disk, state) = setup();
    let disk = clean_disk(disk);
    state.borrow_mut().fua = true;
    let cache = Cache::new(disk, 256 * 1024).ok().unwrap();
    let mut mount = ReadMount::start(cache).unwrap();
    let session = loop {
        if let Some(s) = mount.poll().unwrap() { break s; }
    };
    let mut session = session.into_writable().ok().unwrap();
    session.enable_compound_transactions();

    let mut owner = Owner::new(session).ok().unwrap();
    let access = OpenAccess { uid: 0, gid: 0, requested: 6 };
    let run = |owner: &mut Owner<_>, req: Request| -> Result<SessionEvent, Error> {
        let id = owner.submit(req).ok().unwrap();
        for _ in 0..50_000 {
            if owner.poll() { break; }
        }
        let (actual, res) = owner.take().unwrap();
        assert_eq!(actual, id);
        res
    };

    // 1. Create a 0600 regular file (no 'x' bit), stat it so lookup_cache.inodes caches it.
    let file_opts = CreateOptions { mode: 0o100600, uid: 0, gid: 0, ..create_options() };
    let SessionEvent::Opened(f, st_file) = run(
        &mut owner,
        Request::OpenOrCreatePathChecked {
            parent: "/".into(),
            name: "ephemeral.dat".into(),
            create: Ok(file_opts),
            access,
            follow: true,
        },
    )
    .unwrap() else { panic!("expected Opened") };
    assert!(matches!(run(&mut owner, Request::Close(f)), Ok(SessionEvent::Closed(_))));
    assert!(matches!(
        run(&mut owner, Request::PathMetadataChecked {
            path: "/ephemeral.dat".into(),
            follow: true,
            access: OpenAccess { uid: 0, gid: 0, requested: 0 },
        }),
        Ok(SessionEvent::Metadata(m)) if m.inode == st_file.inode
    ));

    // 2. Unlink the regular file via a fresh path op (reclaims inode st_file.inode).
    assert!(matches!(
        run(&mut owner, Request::RemovePathChecked {
            parent: "/".into(),
            name: "ephemeral.dat".into(),
            directory_entry: false,
            seconds: 123456791,
            nanos: 0,
            access: OpenAccess { uid: 0, gid: 0, requested: 0 },
        }),
        Ok(SessionEvent::Unlinked { .. })
    ));

    // 3. Create a 0700 directory — allocator reuses the freed inode number!
    let dir_opts = CreateOptions { mode: 0o040700, uid: 0, gid: 0, generation: 2, ..create_options() };
    let SessionEvent::Created { inode: dir_ino, .. } = run(
        &mut owner,
        Request::CreatePathChecked {
            parent: "/".into(),
            name: "reused_dir".into(),
            options: dir_opts,
            access: OpenAccess { uid: 0, gid: 0, requested: 3 },
        },
    )
    .unwrap() else { panic!("expected Created dir") };
    assert_eq!(dir_ino, st_file.inode, "expected allocator to reuse freshly freed inode");

    // 4. Immediately create a child file inside /reused_dir — must NOT hit stale 0600 regular inode!
    let SessionEvent::Opened(child, _) = run(
        &mut owner,
        Request::OpenOrCreatePathChecked {
            parent: "/reused_dir".into(),
            name: "big128.bin".into(),
            create: Ok(CreateOptions { generation: 3, ..file_opts }),
            access,
            follow: true,
        },
    )
    .unwrap() else { panic!("expected Opened child in reused_dir") };
    assert!(matches!(run(&mut owner, Request::Close(child)), Ok(SessionEvent::Closed(_))));
    assert!(!owner.failed());

    assert!(owner.begin_checkpoint(true).unwrap());
    for _ in 0..50_000 {
        if !owner.checkpoint_active() { break; }
        let _ = owner.poll();
    }
    let session = owner.into_session().ok().unwrap();
    let cache = session.release().ok().unwrap();
    let _disk = cache.into_inner().ok().unwrap();
    let path = save_image(&state.borrow(), "inode-reuse-lookup-cache");
    let check = std::process::Command::new("e2fsck").arg("-fn").arg(&path).output().unwrap();
    assert!(check.status.success(), "{:?}", check);
}

#[test]
fn batch_stat_inodes_returns_verified_metadata_and_enforces_authority_and_bounds() {
    use aluminos_block::cache::Cache;
    use aluminos_ext4::{
        CreateOptions, Error, MAX_BATCH_STAT_INODES, OpenAccess, OpenKind, ReadMount, SessionEvent,
        owner::{Owner, Request},
    };

    let (disk, _state) = setup();
    let disk = clean_disk(disk);
    let cache = Cache::new(disk, 256 * 1024).ok().unwrap();
    let mut mount = ReadMount::start(cache).unwrap();
    let session = loop {
        if let Some(s) = mount.poll().unwrap() { break s; }
    };
    let mut session = session.into_writable().ok().unwrap();
    session.enable_lazy_checkpoint();
    let mut owner = Owner::new(session).ok().unwrap();

    let run = |owner: &mut Owner<Cache<Disk>>, req: Request| -> Result<SessionEvent, Error> {
        let id = owner.submit(req).map_err(|(e, _)| e)?;
        for _ in 0..50_000 {
            owner.poll();
            if let Some((done, res)) = owner.take() {
                assert_eq!(done, id);
                return res;
            }
        }
        panic!("owner request timeout");
    };

    let SessionEvent::Opened(root, _) = run(
        &mut owner,
        Request::Open { path: "/".into(), kind: OpenKind::Directory, follow: true },
    ).unwrap() else { panic!("root") };

    // Create a 0700 directory owned by uid 0 with 4 files of distinct sizes.
    let dir_opts = CreateOptions { mode: 0o040700, uid: 0, gid: 0, generation: 1, ..create_options() };
    let SessionEvent::Created { .. } = run(
        &mut owner,
        Request::Create { directory: root, name: "batch_dir".into(), options: dir_opts },
    ).unwrap() else { panic!("dir") };
    let SessionEvent::Opened(dir, _) = run(
        &mut owner,
        Request::Open { path: "/batch_dir".into(), kind: OpenKind::Directory, follow: true },
    ).unwrap() else { panic!("open dir") };

    let file_opts = CreateOptions { mode: 0o100644, uid: 0, gid: 0, generation: 2, ..create_options() };
    let mut expected = Vec::new();
    let mut first_file = None;
    for (i, size) in [0usize, 17, 4096, 9001].into_iter().enumerate() {
        let SessionEvent::Opened(f, meta) = run(
            &mut owner,
            Request::CreateOpen { directory: dir, name: format!("f{i}.txt"), options: file_opts },
        ).unwrap() else { panic!("create file") };
        if size > 0 {
            let res = run(
                &mut owner,
                Request::Write { file: f, offset: Some(0), bytes: vec![0x42; size], seconds: 123459200, nanos: 0 },
            );
            match res {
                Ok(SessionEvent::Written { .. }) => {}
                Ok(_) => panic!("unexpected event for write i={i} size={size}"),
                Err(e) => panic!("write failed i={i} size={size}: {e:?}"),
            }
        }
        expected.push((meta.inode, size as u64));
        if first_file.is_none() {
            first_file = Some(f);
        } else {
            let _ = run(&mut owner, Request::Close(f)).unwrap();
        }
    }

    // 1. Authorized batch stat returns all 4 valid files and omits 0 / journal (8) / unallocated inodes.
    let mut query: Vec<u32> = expected.iter().map(|&(ino, _)| ino).collect();
    query.push(0);
    query.push(8);
    query.push(999_999);
    let SessionEvent::BatchMetadata(metas) = run(
        &mut owner,
        Request::BatchStatInodes {
            file: dir,
            inodes: query.clone(),
            access: Some(OpenAccess { uid: 0, gid: 0, requested: 0 }),
        },
    ).unwrap() else { panic!("expected BatchMetadata") };
    assert_eq!(metas.len(), expected.len());
    for (got, &(exp_ino, exp_size)) in metas.iter().zip(expected.iter()) {
        assert_eq!(got.inode, exp_ino);
        assert_eq!(got.size, exp_size);
        assert_eq!(got.mode, 0o100644);
    }

    // 2. Unprivileged caller lacks execute permission on 0700 directory -> Denied.
    let denied = run(
        &mut owner,
        Request::BatchStatInodes {
            file: dir,
            inodes: vec![expected[0].0],
            access: Some(OpenAccess { uid: 1000, gid: 1000, requested: 0 }),
        },
    );
    assert!(matches!(denied, Err(Error::Denied)));

    // 3. Regular file handle rejected as NotDirectory.
    let not_dir = run(
        &mut owner,
        Request::BatchStatInodes {
            file: first_file.unwrap(),
            inodes: vec![expected[0].0],
            access: None,
        },
    );
    assert!(matches!(not_dir, Err(Error::NotDirectory)));

    // 4. Oversized batch rejected at admission charge() as Unsupported.
    let oversized = run(
        &mut owner,
        Request::BatchStatInodes {
            file: dir,
            inodes: vec![expected[0].0; MAX_BATCH_STAT_INODES + 1],
            access: None,
        },
    );
    assert!(matches!(oversized, Err(Error::Unsupported)));

    let _ = run(&mut owner, Request::Close(first_file.unwrap())).unwrap();
    let _ = run(&mut owner, Request::Close(dir)).unwrap();
    let _ = run(&mut owner, Request::Close(root)).unwrap();
    assert!(!owner.failed());
}

#[test]
fn uninit_block_and_inode_groups_initialize_and_pass_e2fsck() {
    use aluminos_block::cache::Cache;
    use aluminos_ext4::{
        CreateOptions, Error, OpenKind, ReadMount, SessionEvent,
        owner::{Owner, Request},
    };
    use std::io::Write;
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ext4-port/test-uninit-bg");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let image_path = dir.join("disk.raw");
    let file = File::create(&image_path).unwrap();
    // 768 MiB = 6 block groups (0..5). Under sparse_super, groups 0, 1, 3, 5 hold
    // backup superblocks and group 2 holds the journal; interior group 4 starts with
    // BLOCK_UNINIT | INODE_UNINIT | ITABLE_ZEROED.
    file.set_len(768 * 1024 * 1024).unwrap();
    drop(file);
    let mk = std::process::Command::new("mke2fs")
        .args([
            "-t", "ext4", "-F", "-q", "-b", "4096", "-I", "256", "-J", "size=8",
            "-O", "none,has_journal,extent,64bit,metadata_csum,dir_index,filetype,flex_bg,sparse_super,large_file,huge_file,extra_isize",
            "-E", "lazy_itable_init=0,lazy_journal_init=0",
        ])
        .arg(&image_path)
        .output()
        .expect("mke2fs");
    assert!(mk.status.success(), "mke2fs failed: {}", String::from_utf8_lossy(&mk.stderr));
    let prep = std::process::Command::new("python3")
        .args([
            "-c",
            "import sys, pathlib; sys.path.insert(0, sys.argv[1]); import namespace_oracle; namespace_oracle.prepare(pathlib.Path(sys.argv[2]))",
        ])
        .arg(std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../toolchains/ext4"))
        .arg(&image_path)
        .output()
        .expect("prepare journal");
    assert!(prep.status.success(), "prepare journal failed: {}", String::from_utf8_lossy(&prep.stderr));

    let uninit_group: usize = {
        let mut f = File::open(&image_path).unwrap();
        let mut found = None;
        for g in 0..6usize {
            let mut gd = [0u8; 64];
            f.seek(SeekFrom::Start(4096 + (g as u64) * 64)).unwrap();
            f.read_exact(&mut gd).unwrap();
            let flags = u16::from_le_bytes(gd[18..20].try_into().unwrap());
            if (flags & 2) != 0 && (flags & 1) != 0 && (flags & 4) != 0 {
                found = Some(g);
                break;
            }
        }
        found.expect("expected at least one BLOCK_UNINIT | INODE_UNINIT | ITABLE_ZEROED group")
    };

    let state = Rc::new(RefCell::new(State { large_transfers: true, ..State::default() }));
    let disk = Disk {
        file: File::open(&image_path).unwrap(),
        state: state.clone(),
        queue: Vec::new(),
        delay: false,
        reads: 0,
        readonly: false,
        flush: true,
    };
    let cache = Cache::new(disk, 4 * 1024 * 1024).ok().unwrap();
    let mut mount = ReadMount::start(cache).unwrap();
    let session = loop {
        if let Some(s) = mount.poll().unwrap() { break s; }
    };
    let mut session = session.into_writable().ok().unwrap();
    session.enable_lazy_checkpoint();
    let mut owner = Owner::new(session).ok().unwrap();

    let run = |owner: &mut Owner<Cache<Disk>>, req: Request| -> Result<SessionEvent, Error> {
        let id = owner.submit(req).map_err(|(e, _)| e)?;
        for _ in 0..500_000 {
            owner.poll();
            if let Some((done, res)) = owner.take() {
                assert_eq!(done, id);
                return res;
            }
        }
        panic!("owner request timeout");
    };

    let SessionEvent::Opened(root, _) = run(
        &mut owner,
        Request::Open { path: "/".into(), kind: OpenKind::Directory, follow: true },
    ).unwrap() else { panic!("root") };

    // Write 520 MiB (52 x 10 MiB) — the four initialized groups together hold < 512 MiB,
    // so allocation MUST initialize `uninit_group`'s BLOCK_UNINIT bitmap cleanly.
    let file_opts = CreateOptions { mode: 0o100644, uid: 0, gid: 0, generation: 1, ..create_options() };
    let SessionEvent::Opened(big, _) = run(
        &mut owner,
        Request::CreateOpen { directory: root, name: "spill.bin".into(), options: file_opts },
    ).unwrap() else { panic!("create spill.bin") };
    for chunk_idx in 0u64..52 {
        let byte = 0x30u8.wrapping_add(chunk_idx as u8);
        let res = run(
            &mut owner,
            Request::Write {
                file: big,
                offset: Some(chunk_idx * (10 * 1024 * 1024)),
                bytes: vec![byte; 10 * 1024 * 1024],
                seconds: 123459300 + chunk_idx,
                nanos: 0,
            },
        );
        match res {
            Ok(SessionEvent::Written { .. }) => {}
            Ok(_) => panic!("unexpected event for chunk {chunk_idx}"),
            Err(e) => panic!("chunk {chunk_idx} failed: {e:?}"),
        }
    }
    // Verify last chunk reads back intact from the formerly BLOCK_UNINIT group.
    let SessionEvent::Read(tail) = run(
        &mut owner,
        Request::Read { file: big, offset: 51 * (10 * 1024 * 1024), length: 4096 },
    ).unwrap() else { panic!("read tail") };
    assert!(tail.as_ref().iter().all(|&b| b == 0x30u8.wrapping_add(51)));

    let _ = run(&mut owner, Request::Close(big)).unwrap();
    let _ = run(&mut owner, Request::Close(root)).unwrap();
    if owner.begin_checkpoint(true).unwrap() {
        for _ in 0..500_000 {
            if !owner.checkpoint_active() { break; }
            let _ = owner.poll();
        }
    }
    assert!(!owner.failed());
    let session = owner.into_session().ok().unwrap();
    let cache = session.release().ok().unwrap();
    let _disk = cache.into_inner().ok().unwrap();

    // Flush all durable writes back to image_path and verify with e2fsck -fn.
    {
        let mut out = std::fs::OpenOptions::new().read(true).write(true).open(&image_path).unwrap();
        for (&sector, bytes) in &state.borrow().stable {
            out.seek(SeekFrom::Start(sector * 512)).unwrap();
            out.write_all(bytes).unwrap();
        }
        out.sync_all().unwrap();
        let mut gd = [0u8; 64];
        out.seek(SeekFrom::Start(4096 + (uninit_group as u64) * 64)).unwrap();
        out.read_exact(&mut gd).unwrap();
        let flags_after = u16::from_le_bytes(gd[18..20].try_into().unwrap());
        assert_eq!(flags_after & 2, 0, "group {uninit_group} BLOCK_UNINIT must be cleared after spill allocation");
    }

    let fsck = std::process::Command::new("e2fsck").args(["-fn"]).arg(&image_path).output().expect("e2fsck");
    assert!(
        fsck.status.success(),
        "e2fsck -fn failed:\n{}\n{}",
        String::from_utf8_lossy(&fsck.stdout),
        String::from_utf8_lossy(&fsck.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn make_fresh_ext4_image(name: &str, mib: u64) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../target/ext4-port/test-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let image_path = dir.join("disk.raw");
    let file = File::create(&image_path).unwrap();
    file.set_len(mib * 1024 * 1024).unwrap();
    drop(file);
    let mk = std::process::Command::new("mke2fs")
        .args([
            "-t", "ext4", "-F", "-q", "-b", "4096", "-I", "256", "-J", "size=8",
            "-O", "none,has_journal,extent,64bit,metadata_csum,dir_index,filetype,flex_bg,sparse_super,large_file,huge_file,extra_isize",
            "-E", "lazy_itable_init=0,lazy_journal_init=0",
        ])
        .arg(&image_path)
        .output()
        .expect("mke2fs");
    assert!(mk.status.success(), "mke2fs failed: {}", String::from_utf8_lossy(&mk.stderr));
    let prep = std::process::Command::new("python3")
        .args([
            "-c",
            "import sys, pathlib; sys.path.insert(0, sys.argv[1]); import namespace_oracle; namespace_oracle.prepare(pathlib.Path(sys.argv[2]))",
        ])
        .arg(std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../toolchains/ext4"))
        .arg(&image_path)
        .output()
        .expect("prepare journal");
    assert!(prep.status.success(), "prepare journal failed: {}", String::from_utf8_lossy(&prep.stderr));
    (dir, image_path)
}

fn flush_stable_and_fsck(image_path: &std::path::Path, stable: &BTreeMap<u64, Vec<u8>>) {
    use std::io::Write;
    let mut out = std::fs::OpenOptions::new().read(true).write(true).open(image_path).unwrap();
    for (&sector, bytes) in stable {
        out.seek(SeekFrom::Start(sector * 512)).unwrap();
        out.write_all(bytes).unwrap();
    }
    out.sync_all().unwrap();
    drop(out);
    let fsck = std::process::Command::new("e2fsck").args(["-fn"]).arg(image_path).output().expect("e2fsck");
    assert!(
        fsck.status.success(),
        "e2fsck -fn failed on {}:\n{}\n{}",
        image_path.display(),
        String::from_utf8_lossy(&fsck.stdout),
        String::from_utf8_lossy(&fsck.stderr)
    );
}

#[test]
fn out_of_order_write_on_depth_ge1_rekeys_ancestors_and_passes_e2fsck() {
    use aluminos_block::cache::Cache;
    use aluminos_ext4::{
        CreateOptions, OpenKind, ReadMount, SessionEvent,
        owner::{Owner, Request},
    };
    let (dir, image_path) = make_fresh_ext4_image("ooo-depth1", 64);
    let state = Rc::new(RefCell::new(State { large_transfers: true, ..State::default() }));
    let disk = Disk { file: File::open(&image_path).unwrap(), state: state.clone(), queue: Vec::new(), delay: false, reads: 0, readonly: false, flush: true };
    let cache = Cache::new(disk, 2 * 1024 * 1024).ok().unwrap();
    let mut mount = ReadMount::start(cache).unwrap();
    let session = loop { if let Some(s) = mount.poll().unwrap() { break s; } };
    let mut session = session.into_writable().ok().unwrap();
    session.enable_lazy_checkpoint();
    let mut owner = Owner::new(session).ok().unwrap();
    let run = |owner: &mut Owner<Cache<Disk>>, req: Request| -> Result<SessionEvent, Error> {
        let id = owner.submit(req).map_err(|(e, _)| e)?;
        for _ in 0..500_000 {
            owner.poll();
            if let Some((done, res)) = owner.take() { assert_eq!(done, id); return res; }
        }
        panic!("owner request timeout");
    };
    let SessionEvent::Opened(root, _) = run(&mut owner, Request::Open { path: "/".into(), kind: OpenKind::Directory, follow: true }).unwrap() else { panic!("root") };
    let opts = CreateOptions { mode: 0o100644, uid: 0, gid: 0, generation: 1, ..create_options() };
    let SessionEvent::Opened(file, _) = run(&mut owner, Request::CreateOpen { directory: root, name: "ooo.bin".into(), options: opts }).unwrap() else { panic!("create") };

    // Write 6 disjoint blocks starting at logical 100 -> grows inline root to depth 1 with ei_block=100.
    let mut expected_blocks: BTreeMap<u64, u8> = BTreeMap::new();
    for (step, blk) in [100u64, 102, 104, 106, 108, 110].into_iter().enumerate() {
        let fill = 0x41u8 + step as u8;
        let res = run(&mut owner, Request::Write { file, offset: Some(blk * 4096), bytes: vec![fill; 4096], seconds: 123456790 + step as u64, nanos: 0 }).unwrap();
        assert!(matches!(res, SessionEvent::Written { .. }));
        expected_blocks.insert(blk, fill);
    }
    // Out-of-order writes BEFORE ei_block=100 (rekeying root index from 100 -> 50 -> 0) and in-between.
    for (step, (blk, fill)) in [(50u64, 0xA1u8), (0, 0xB2), (25, 0xC3), (101, 0xD4)].into_iter().enumerate() {
        let res = run(&mut owner, Request::Write { file, offset: Some(blk * 4096), bytes: vec![fill; 4096], seconds: 123456810 + step as u64, nanos: 0 }).unwrap();
        assert!(matches!(res, SessionEvent::Written { .. }));
        expected_blocks.insert(blk, fill);
    }
    // Verify all written blocks and surrounding sparse holes.
    for blk in [0u64, 1, 25, 26, 50, 51, 99, 100, 101, 102, 103, 110] {
        let SessionEvent::Read(data) = run(&mut owner, Request::Read { file, offset: blk * 4096, length: 4096 }).unwrap() else { panic!("read") };
        let expect_byte = expected_blocks.get(&blk).copied().unwrap_or(0);
        assert!(data.as_ref().iter().all(|&b| b == expect_byte), "mismatch at logical block {blk}");
    }
    let _ = run(&mut owner, Request::Close(file)).unwrap();
    let _ = run(&mut owner, Request::Close(root)).unwrap();
    if owner.begin_checkpoint(true).unwrap() {
        for _ in 0..500_000 { if !owner.checkpoint_active() { break; } let _ = owner.poll(); }
    }
    assert!(!owner.failed());
    let _ = owner.into_session().ok().unwrap().release().ok().unwrap().into_inner().ok().unwrap();
    flush_stable_and_fsck(&image_path, &state.borrow().stable);
    let stat = std::process::Command::new("debugfs").args(["-R", "stat /ooo.bin"]).arg(&image_path).output().unwrap();
    assert!(String::from_utf8_lossy(&stat.stdout).contains("(ETB0)"), "expected external extent leaf");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn depth_two_plus_extent_tree_splits_and_mid_leaf_out_of_order_writes_pass_e2fsck() {
    use aluminos_block::cache::Cache;
    use aluminos_ext4::{
        CreateOptions, OpenKind, ReadMount, SessionEvent,
        owner::{Owner, Request, WriteBatchEntry, WriteRun},
    };
    let (dir, image_path) = make_fresh_ext4_image("depth2-splits", 128);
    let state = Rc::new(RefCell::new(State { large_transfers: true, ..State::default() }));
    let disk = Disk { file: File::open(&image_path).unwrap(), state: state.clone(), queue: Vec::new(), delay: false, reads: 0, readonly: false, flush: true };
    let cache = Cache::new(disk, 4 * 1024 * 1024).ok().unwrap();
    let mut mount = ReadMount::start(cache).unwrap();
    let session = loop { if let Some(s) = mount.poll().unwrap() { break s; } };
    let mut session = session.into_writable().ok().unwrap();
    session.enable_lazy_checkpoint();
    let mut owner = Owner::new(session).ok().unwrap();
    let run = |owner: &mut Owner<Cache<Disk>>, req: Request| -> Result<SessionEvent, Error> {
        let id = owner.submit(req).map_err(|(e, _)| e)?;
        for _ in 0..500_000 {
            owner.poll();
            if let Some((done, res)) = owner.take() { assert_eq!(done, id); return res; }
        }
        panic!("owner request timeout");
    };
    let SessionEvent::Opened(root, _) = run(&mut owner, Request::Open { path: "/".into(), kind: OpenKind::Directory, follow: true }).unwrap() else { panic!("root") };
    let opts = CreateOptions { mode: 0o100644, uid: 0, gid: 0, generation: 1, ..create_options() };
    let SessionEvent::Opened(file, _) = run(&mut owner, Request::CreateOpen { directory: root, name: "deep.bin".into(), options: opts }).unwrap() else { panic!("create") };

    // Insert 1,720 non-mergeable extents (6 leaves -> depth 2, beyond 5 leaves!) starting at logical 2000.
    let total_extents = 1720u64;
    let mut idx = 0u64;
    let mut ts = 123457000u64;
    while idx < total_extents {
        let batch = (total_extents - idx).min(128);
        let mut runs = Vec::with_capacity(batch as usize);
        for j in 0..batch {
            let k = idx + j;
            let fill = ((k % 251) as u8).max(1);
            runs.push(WriteRun { offset: (2000 + k * 2) * 4096, bytes: vec![fill; 4096].into() });
        }
        let res = run(&mut owner, Request::WriteBatch {
            entries: vec![WriteBatchEntry { file, runs, min_size: None }],
            seconds: ts,
            nanos: 0,
        }).unwrap();
        assert!(matches!(res, SessionEvent::WrittenBatch { .. }));
        idx += batch;
        ts += 1;
    }

    // Mid-leaf split inside full leaf 0 (logical 2001 between 2000 and 2002) at depth 2!
    let res = run(&mut owner, Request::Write { file, offset: Some(2001 * 4096), bytes: vec![0xE1; 4096], seconds: ts + 1, nanos: 0 }).unwrap();
    assert!(matches!(res, SessionEvent::Written { .. }));
    // Out-of-order write at logical 0 on depth-2 tree -> rekeys both external depth-1 index AND inline root!
    let res = run(&mut owner, Request::Write { file, offset: Some(0), bytes: vec![0xE2; 4096], seconds: ts + 2, nanos: 0 }).unwrap();
    assert!(matches!(res, SessionEvent::Written { .. }));
    // Out-of-order write at logical 1000 between 0 and 2000.
    let res = run(&mut owner, Request::Write { file, offset: Some(1000 * 4096), bytes: vec![0xE3; 4096], seconds: ts + 3, nanos: 0 }).unwrap();
    assert!(matches!(res, SessionEvent::Written { .. }));

    // Verify reads across the depth-2 tree.
    for (blk, expect_byte) in [
        (0u64, 0xE2u8), (1, 0), (1000, 0xE3), (1999, 0),
        (2000, 1), (2001, 0xE1), (2002, 1), (2003, 0),
        (2000 + 340 * 2, ((340 % 251) as u8).max(1)),
        (2000 + 1719 * 2, ((1719 % 251) as u8).max(1)),
    ] {
        let SessionEvent::Read(data) = run(&mut owner, Request::Read { file, offset: blk * 4096, length: 4096 }).unwrap() else { panic!("read") };
        assert!(data.as_ref().iter().all(|&b| b == expect_byte), "mismatch at logical block {blk}");
    }

    let _ = run(&mut owner, Request::Close(file)).unwrap();
    let _ = run(&mut owner, Request::Close(root)).unwrap();
    if owner.begin_checkpoint(true).unwrap() {
        for _ in 0..500_000 { if !owner.checkpoint_active() { break; } let _ = owner.poll(); }
    }
    assert!(!owner.failed());
    let _ = owner.into_session().ok().unwrap().release().ok().unwrap().into_inner().ok().unwrap();
    flush_stable_and_fsck(&image_path, &state.borrow().stable);
    let stat = std::process::Command::new("debugfs").args(["-R", "stat /deep.bin"]).arg(&image_path).output().unwrap();
    let stat_text = String::from_utf8_lossy(&stat.stdout);
    assert!(stat_text.contains("(ETB1)"), "expected depth >= 2 extent tree:\n{stat_text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fragmented_one_block_and_cross_group_metadata_allocation_pass_e2fsck() {
    use aluminos_block::cache::Cache;
    use aluminos_ext4::{
        CreateOptions, OpenKind, ReadMount, SessionEvent,
        owner::{Owner, Request},
    };
    let read_group_free = |image_path: &std::path::Path, group: u64| -> u32 {
        let mut f = File::open(image_path).unwrap();
        let mut gd = [0u8; 64];
        f.seek(SeekFrom::Start(4096 + group * 64)).unwrap();
        f.read_exact(&mut gd).unwrap();
        u32::from(u16::from_le_bytes(gd[12..14].try_into().unwrap()))
            | (u32::from(u16::from_le_bytes(gd[44..46].try_into().unwrap())) << 16)
    };

    // Part 1: Real 1-block checkerboard fragmentation (no artificial bitmap edits) -> 32 KiB write passes e2fsck.
    {
        let (dir, image_path) = make_fresh_ext4_image("fragmented-1blk-real", 32);
        let initial_free = read_group_free(&image_path, 0) as usize;
        assert!(initial_free > 128, "expected >128 free blocks in 32 MiB image, got {initial_free}");
        let state = Rc::new(RefCell::new(State { large_transfers: true, ..State::default() }));
        let disk = Disk { file: File::open(&image_path).unwrap(), state: state.clone(), queue: Vec::new(), delay: false, reads: 0, readonly: false, flush: true };
        let cache = Cache::new(disk, 2 * 1024 * 1024).ok().unwrap();
        let mut mount = ReadMount::start(cache).unwrap();
        let session = loop { if let Some(s) = mount.poll().unwrap() { break s; } };
        let session = session.into_writable().ok().unwrap();
        let mut owner = Owner::new(session).ok().unwrap();
        let run = |owner: &mut Owner<Cache<Disk>>, req: Request| -> Result<SessionEvent, Error> {
            let id = owner.submit(req).map_err(|(e, _)| e)?;
            for _ in 0..500_000 { owner.poll(); if let Some((done, res)) = owner.take() { assert_eq!(done, id); return res; } }
            panic!("owner timeout");
        };
        let SessionEvent::Opened(root, _) = run(&mut owner, Request::Open { path: "/".into(), kind: OpenKind::Directory, follow: true }).unwrap() else { panic!("root") };
        let opts = CreateOptions { mode: 0o100644, uid: 0, gid: 0, generation: 1, ..create_options() };

        // Consume all large contiguous runs with a real filler file, leaving ~64 blocks.
        let SessionEvent::Opened(fill, _) = run(&mut owner, Request::CreateOpen { directory: root, name: "fill.bin".into(), options: opts }).unwrap() else { panic!("fill") };
        let bulk_blocks = initial_free.saturating_sub(64);
        let mut written_blocks = 0usize;
        while written_blocks < bulk_blocks {
            let chunk = (bulk_blocks - written_blocks).min(64);
            let res = run(&mut owner, Request::Write { file: fill, offset: None, bytes: vec![0x11u8; chunk * 4096], seconds: 123456800, nanos: 0 }).unwrap();
            assert!(matches!(res, SessionEvent::Written { .. }));
            written_blocks += chunk;
        }
        let _ = run(&mut owner, Request::Close(fill)).unwrap();

        // Create 1-block files sequentially until disk is completely full.
        let mut created_small = 0usize;
        for i in 0..128usize {
            let name = format!("s{i}.bin");
            let f = match run(&mut owner, Request::CreateOpen { directory: root, name: name.clone(), options: opts }) {
                Ok(SessionEvent::Opened(f, _)) => f,
                Err(Error::NoSpace) => break,
                Err(e) => panic!("unexpected create error: {e:?}"),
                Ok(_) => panic!("unexpected create event"),
            };
            match run(&mut owner, Request::Write { file: f, offset: None, bytes: vec![0x22u8; 4096], seconds: 123456801, nanos: 0 }) {
                Ok(SessionEvent::Written { .. }) => {
                    let _ = run(&mut owner, Request::Close(f)).unwrap();
                    created_small += 1;
                }
                Err(Error::NoSpace) => {
                    let _ = run(&mut owner, Request::Close(f)).unwrap();
                    let _ = run(&mut owner, Request::Remove { directory: root, name, directory_entry: false, seconds: 123456802, nanos: 0 }).unwrap();
                    break;
                }
                Err(e) => panic!("unexpected write error: {e:?}"),
                Ok(_) => panic!("unexpected write event"),
            }
        }
        assert!(created_small >= 24, "expected >=24 small files, got {created_small}");

        // Delete every even small file, leaving ONLY isolated 1-block free holes (no 2-block contiguous runs).
        for i in (0..created_small).step_by(2) {
            let _ = run(&mut owner, Request::Remove { directory: root, name: format!("s{i}.bin"), directory_entry: false, seconds: 123456803, nanos: 0 }).unwrap();
        }

        // Now write a 32 KiB (8-block) file across those isolated 1-block holes!
        let payload: Vec<u8> = (0..32 * 1024usize).map(|i| ((i * 29 + 7) % 251) as u8).collect();
        let SessionEvent::Opened(target, _) = run(&mut owner, Request::CreateOpen { directory: root, name: "frag.bin".into(), options: opts }).unwrap() else { panic!("target") };
        let res = run(&mut owner, Request::Write { file: target, offset: None, bytes: payload.clone(), seconds: 123456804, nanos: 0 }).unwrap();
        assert!(matches!(res, SessionEvent::Written { bytes: 32768, .. }));
        let SessionEvent::Read(readback) = run(&mut owner, Request::Read { file: target, offset: 0, length: payload.len() }).unwrap() else { panic!("readback") };
        assert_eq!(readback.as_ref(), payload.as_slice());

        let _ = run(&mut owner, Request::Close(target)).unwrap();
        let _ = run(&mut owner, Request::Close(root)).unwrap();
        if owner.begin_checkpoint(true).unwrap() {
            for _ in 0..500_000 { if !owner.checkpoint_active() { break; } let _ = owner.poll(); }
        }
        assert!(!owner.failed());
        let _ = owner.into_session().ok().unwrap().release().ok().unwrap().into_inner().ok().unwrap();
        flush_stable_and_fsck(&image_path, &state.borrow().stable);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Part 2: Cross-group metadata block allocation when group 0 has EXACTLY 1 free block left (real files, passes e2fsck).
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ext4-port/test-cross-group-meta");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let image_path = dir.join("disk.raw");
    let file = File::create(&image_path).unwrap();
    file.set_len(64 * 1024 * 1024).unwrap();
    drop(file);
    let mk = std::process::Command::new("mke2fs")
        .args([
            "-t", "ext4", "-F", "-q", "-b", "4096", "-g", "8192", "-I", "256", "-J", "size=8",
            "-O", "none,has_journal,extent,64bit,metadata_csum,dir_index,filetype,flex_bg,sparse_super,large_file,huge_file,extra_isize",
            "-E", "lazy_itable_init=0,lazy_journal_init=0",
        ])
        .arg(&image_path)
        .output()
        .expect("mke2fs");
    assert!(mk.status.success(), "mke2fs failed: {}", String::from_utf8_lossy(&mk.stderr));
    let prep = std::process::Command::new("python3")
        .args([
            "-c",
            "import sys, pathlib; sys.path.insert(0, sys.argv[1]); import namespace_oracle; namespace_oracle.prepare(pathlib.Path(sys.argv[2]))",
        ])
        .arg(std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../toolchains/ext4"))
        .arg(&image_path)
        .output()
        .expect("prepare journal");
    assert!(prep.status.success(), "prepare journal failed: {}", String::from_utf8_lossy(&prep.stderr));

    // Create /cross.bin with 4 disjoint inline extents in group 0, then fill remaining group 0 blocks down to 1 free block.
    {
        let state = Rc::new(RefCell::new(State { large_transfers: true, ..State::default() }));
        let disk = Disk { file: File::open(&image_path).unwrap(), state: state.clone(), queue: Vec::new(), delay: false, reads: 0, readonly: false, flush: true };
        let cache = Cache::new(disk, 2 * 1024 * 1024).ok().unwrap();
        let mut mount = ReadMount::start(cache).unwrap();
        let session = loop { if let Some(s) = mount.poll().unwrap() { break s; } };
        let session = session.into_writable().ok().unwrap();
        let mut owner = Owner::new(session).ok().unwrap();
        let run = |owner: &mut Owner<Cache<Disk>>, req: Request| -> Result<SessionEvent, Error> {
            let id = owner.submit(req).map_err(|(e, _)| e)?;
            for _ in 0..500_000 { owner.poll(); if let Some((done, res)) = owner.take() { assert_eq!(done, id); return res; } }
            panic!("owner timeout");
        };
        let SessionEvent::Opened(root, _) = run(&mut owner, Request::Open { path: "/".into(), kind: OpenKind::Directory, follow: true }).unwrap() else { panic!("root") };
        let opts = CreateOptions { mode: 0o100644, uid: 0, gid: 0, generation: 1, ..create_options() };
        let SessionEvent::Opened(file, _) = run(&mut owner, Request::CreateOpen { directory: root, name: "cross.bin".into(), options: opts }).unwrap() else { panic!("create") };
        for i in 0u64..4 {
            let res = run(&mut owner, Request::Write { file, offset: Some((i * 2) * 4096), bytes: vec![0x30 + i as u8; 4096], seconds: 123456810 + i, nanos: 0 }).unwrap();
            assert!(matches!(res, SessionEvent::Written { .. }));
        }
        let _ = run(&mut owner, Request::Close(file)).unwrap();
        let _ = run(&mut owner, Request::Close(root)).unwrap();
        if owner.begin_checkpoint(true).unwrap() {
            for _ in 0..500_000 { if !owner.checkpoint_active() { break; } let _ = owner.poll(); }
        }
        let _ = owner.into_session().ok().unwrap().release().ok().unwrap().into_inner().ok().unwrap();
        flush_stable_and_fsck(&image_path, &state.borrow().stable);
    }

    // Fill group 0 down to EXACTLY 1 free block using a real file /fill_g0.bin.
    let g0_free_before_fill = read_group_free(&image_path, 0) as usize;
    let g1_free_before_fill = read_group_free(&image_path, 1) as usize;
    assert!(g0_free_before_fill >= 2 && g1_free_before_fill >= 16, "unexpected group free counts: g0={g0_free_before_fill}, g1={g1_free_before_fill}");
    {
        let state = Rc::new(RefCell::new(State { large_transfers: true, ..State::default() }));
        let disk = Disk { file: File::open(&image_path).unwrap(), state: state.clone(), queue: Vec::new(), delay: false, reads: 0, readonly: false, flush: true };
        let cache = Cache::new(disk, 2 * 1024 * 1024).ok().unwrap();
        let mut mount = ReadMount::start(cache).unwrap();
        let session = loop { if let Some(s) = mount.poll().unwrap() { break s; } };
        let session = session.into_writable().ok().unwrap();
        let mut owner = Owner::new(session).ok().unwrap();
        let run = |owner: &mut Owner<Cache<Disk>>, req: Request| -> Result<SessionEvent, Error> {
            let id = owner.submit(req).map_err(|(e, _)| e)?;
            for _ in 0..500_000 { owner.poll(); if let Some((done, res)) = owner.take() { assert_eq!(done, id); return res; } }
            panic!("owner timeout");
        };
        let SessionEvent::Opened(root, _) = run(&mut owner, Request::Open { path: "/".into(), kind: OpenKind::Directory, follow: true }).unwrap() else { panic!("root") };
        let opts = CreateOptions { mode: 0o100644, uid: 0, gid: 0, generation: 1, ..create_options() };
        let SessionEvent::Opened(fill, _) = run(&mut owner, Request::CreateOpen { directory: root, name: "fill_g0.bin".into(), options: opts }).unwrap() else { panic!("fill_g0") };
        let mut remaining = g0_free_before_fill - 1;
        while remaining > 0 {
            let chunk = remaining.min(64);
            let res = run(&mut owner, Request::Write { file: fill, offset: None, bytes: vec![0x77u8; chunk * 4096], seconds: 123456820, nanos: 0 }).unwrap();
            assert!(matches!(res, SessionEvent::Written { .. }));
            remaining -= chunk;
        }
        let _ = run(&mut owner, Request::Close(fill)).unwrap();
        let _ = run(&mut owner, Request::Close(root)).unwrap();
        if owner.begin_checkpoint(true).unwrap() {
            for _ in 0..500_000 { if !owner.checkpoint_active() { break; } let _ = owner.poll(); }
        }
        let _ = owner.into_session().ok().unwrap().release().ok().unwrap().into_inner().ok().unwrap();
        flush_stable_and_fsck(&image_path, &state.borrow().stable);
    }
    let g0_free_mid = read_group_free(&image_path, 0);
    let g1_free_mid = read_group_free(&image_path, 1);
    assert_eq!(g0_free_mid, 1, "expected group 0 to have exactly 1 free block left, got {g0_free_mid} (g1={g1_free_mid})");

    // Write 5th disjoint extent: data takes group 0's last free block; metadata leaf MUST allocate from group 1!
    {
        let state = Rc::new(RefCell::new(State { large_transfers: true, ..State::default() }));
        let disk = Disk { file: File::open(&image_path).unwrap(), state: state.clone(), queue: Vec::new(), delay: false, reads: 0, readonly: false, flush: true };
        let cache = Cache::new(disk, 2 * 1024 * 1024).ok().unwrap();
        let mut mount = ReadMount::start(cache).unwrap();
        let session = loop { if let Some(s) = mount.poll().unwrap() { break s; } };
        let session = session.into_writable().ok().unwrap();
        let mut owner = Owner::new(session).ok().unwrap();
        let run = |owner: &mut Owner<Cache<Disk>>, req: Request| -> Result<SessionEvent, Error> {
            let id = owner.submit(req).map_err(|(e, _)| e)?;
            for _ in 0..500_000 { owner.poll(); if let Some((done, res)) = owner.take() { assert_eq!(done, id); return res; } }
            panic!("owner timeout");
        };
        let SessionEvent::Opened(file, _) = run(&mut owner, Request::Open { path: "/cross.bin".into(), kind: OpenKind::Regular, follow: true }).unwrap() else { panic!("open cross.bin") };
        let res = run(&mut owner, Request::Write { file, offset: Some(8 * 4096), bytes: vec![0x34u8; 4096], seconds: 123456850, nanos: 0 }).unwrap();
        assert!(matches!(res, SessionEvent::Written { .. }));
        for i in 0u64..5 {
            let SessionEvent::Read(data) = run(&mut owner, Request::Read { file, offset: (i * 2) * 4096, length: 4096 }).unwrap() else { panic!("read") };
            assert!(data.as_ref().iter().all(|&b| b == 0x30 + i as u8), "mismatch at extent {i}");
        }
        let _ = run(&mut owner, Request::Close(file)).unwrap();
        if owner.begin_checkpoint(true).unwrap() {
            for _ in 0..500_000 { if !owner.checkpoint_active() { break; } let _ = owner.poll(); }
        }
        let _ = owner.into_session().ok().unwrap().release().ok().unwrap().into_inner().ok().unwrap();
        flush_stable_and_fsck(&image_path, &state.borrow().stable);
    }
    assert_eq!(read_group_free(&image_path, 0), 0, "group 0 last free block should have been consumed");
    assert_eq!(read_group_free(&image_path, 1), g1_free_mid - 1, "metadata leaf block should have been allocated from group 1");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn large_multi_tx_truncate_and_unlink_beyond_64_nodes_preserve_free_space_and_crash_safety() {
    use aluminos_block::cache::Cache;
    use aluminos_ext4::{
        CreateOptions, OpenKind, ReadMount, SessionEvent,
        owner::{Owner, Request, WriteBatchEntry, WriteRun},
    };
    let (dir, image_path) = make_fresh_ext4_image("large-trunc-unlink", 256);

    // Helper: create a file with 73 extent leaves (> 64 tree nodes, 24,576 disjoint 4 KiB extents).
    let build_huge_file = |image_path: &std::path::Path, file_name: &str, base_ts: u64| {
        let state = Rc::new(RefCell::new(State { large_transfers: true, ..State::default() }));
        let disk = Disk { file: File::open(image_path).unwrap(), state: state.clone(), queue: Vec::new(), delay: false, reads: 0, readonly: false, flush: true };
        let cache = Cache::new(disk, 4 * 1024 * 1024).ok().unwrap();
        let mut mount = ReadMount::start(cache).unwrap();
        let session = loop { if let Some(s) = mount.poll().unwrap() { break s; } };
        let mut session = session.into_writable().ok().unwrap();
        session.enable_lazy_checkpoint();
        let mut owner = Owner::new(session).ok().unwrap();
        let run = |owner: &mut Owner<Cache<Disk>>, req: Request| -> Result<SessionEvent, Error> {
            let id = owner.submit(req).map_err(|(e, _)| e)?;
            for _ in 0..1_000_000 { owner.poll(); if let Some((done, res)) = owner.take() { assert_eq!(done, id); return res; } }
            panic!("owner timeout");
        };
        let SessionEvent::Opened(root, _) = run(&mut owner, Request::Open { path: "/".into(), kind: OpenKind::Directory, follow: true }).unwrap() else { panic!("root") };
        let opts = CreateOptions { mode: 0o100644, uid: 0, gid: 0, generation: 1, ..create_options() };
        let SessionEvent::Opened(file, _) = run(&mut owner, Request::CreateOpen { directory: root, name: file_name.into(), options: opts }).unwrap() else { panic!("create") };
        let total_extents = 24_576u64; // 73 leaves (> 64 extent tree nodes)
        let mut idx = 0u64;
        let mut ts = base_ts;
        while idx < total_extents {
            let batch = (total_extents - idx).min(256);
            let mut runs = Vec::with_capacity(batch as usize);
            for j in 0..batch {
                let k = idx + j;
                let fill = ((k % 251) as u8).max(1);
                runs.push(WriteRun { offset: (k * 2) * 4096, bytes: vec![fill; 4096].into() });
            }
            let res = run(&mut owner, Request::WriteBatch {
                entries: vec![WriteBatchEntry { file, runs, min_size: None }],
                seconds: ts,
                nanos: 0,
            }).unwrap();
            assert!(matches!(res, SessionEvent::WrittenBatch { .. }));
            idx += batch;
            ts += 1;
        }
        let _ = run(&mut owner, Request::Close(file)).unwrap();
        let _ = run(&mut owner, Request::Close(root)).unwrap();
        if owner.begin_checkpoint(true).unwrap() {
            for _ in 0..500_000 { if !owner.checkpoint_active() { break; } let _ = owner.poll(); }
        }
        assert!(!owner.failed());
        let _ = owner.into_session().ok().unwrap().release().ok().unwrap().into_inner().ok().unwrap();
        flush_stable_and_fsck(image_path, &state.borrow().stable);
    };

    let read_sb_free = |image_path: &std::path::Path| -> u64 {
        let mut f = File::open(image_path).unwrap();
        let mut sb = [0u8; 1024];
        f.seek(SeekFrom::Start(1024)).unwrap();
        f.read_exact(&mut sb).unwrap();
        u64::from(u32::from_le_bytes(sb[12..16].try_into().unwrap()))
            | (u64::from(u32::from_le_bytes(sb[344..348].try_into().unwrap())) << 32)
    };

    let free_initial = read_sb_free(&image_path);

    // Part A: Multi-transaction truncate on a > 64-node file, verifying intermediate crash safety!
    build_huge_file(&image_path, "huge_trunc.bin", 123458000);
    let free_after_huge = read_sb_free(&image_path);
    assert!(free_after_huge + 24_600 <= free_initial, "huge file should consume > 24,600 blocks");
    {
        let state = Rc::new(RefCell::new(State { large_transfers: true, ..State::default() }));
        let disk = Disk { file: File::open(&image_path).unwrap(), state: state.clone(), queue: Vec::new(), delay: false, reads: 0, readonly: false, flush: true };
        let mut mount = ReadMount::start(disk).unwrap();
        let session = loop { if let Some(s) = mount.poll().unwrap() { break s; } };
        let mut session = session.into_writable().ok().unwrap();
        session.open_path("/huge_trunc.bin").unwrap();
        let SessionEvent::Opened(file, _) = session_event(&mut session) else { panic!("open huge_trunc") };
        let target_size = 10 * 4096 + 137;
        session.truncate(file, target_size, 123459000, 0).unwrap();
        // Drive truncate step-by-step and capture an intermediate clean transaction snapshot!
        let mut intermediate_snapshot: Option<BTreeMap<u64, Vec<u8>>> = None;
        let mut last_flushes = state.borrow().flushes;
        let mut done_ev = None;
        for _ in 0..500_000 {
            if let Some(ev) = session.poll().unwrap() {
                done_ev = Some(ev);
                break;
            }
            let s = state.borrow();
            if intermediate_snapshot.is_none() && s.flushes > last_flushes && s.stable.get(&2).is_some_and(|sb| sb[96] & 4 == 0) {
                intermediate_snapshot = Some(s.stable.clone());
            }
            last_flushes = s.flushes;
        }
        assert!(matches!(done_ev, Some(SessionEvent::Truncated { file: f, size }) if f == file && size == target_size));
        // Verify intermediate snapshot (after partial tx 1) is 100% e2fsck-clean!
        let mid_stable = intermediate_snapshot.expect("expected at least one intermediate clean transaction during >64-node truncate");
        let mid_path = dir.join("mid-crash.raw");
        std::fs::copy(&image_path, &mid_path).unwrap();
        flush_stable_and_fsck(&mid_path, &mid_stable);
        let mid_free = read_sb_free(&mid_path);
        assert!(mid_free > free_after_huge, "intermediate truncate tx must already have freed blocks");

        // Verify surviving prefix + zeroed tail, then truncate(0).
        session.read_at(file, 0, 4096).unwrap();
        let SessionEvent::Read(b0) = session_event(&mut session) else { panic!("read 0") };
        assert!(b0.as_ref().iter().all(|&b| b == 1));
        session.read_at(file, 10 * 4096, 4096).unwrap();
        let SessionEvent::Read(b10) = session_event(&mut session) else { panic!("read 10") };
        assert_eq!(b10.len(), 137);
        assert!(b10.as_ref().iter().all(|&b| b == 5));

        session.truncate(file, 0, 123459001, 0).unwrap();
        assert!(matches!(session_event(&mut session), SessionEvent::Truncated { size: 0, .. }));
        session.close(file).unwrap();
        assert!(session.release().is_ok());
        flush_stable_and_fsck(&image_path, &state.borrow().stable);
    }
    assert_eq!(read_sb_free(&image_path), free_initial, "truncate(0) must restore all data and extent-tree blocks");

    // Part B: Multi-transaction unlink on a > 64-node closed regular file!
    build_huge_file(&image_path, "huge_unlink.bin", 123460000);
    let free_after_second = read_sb_free(&image_path);
    assert!(free_after_second + 24_600 <= free_initial);
    {
        let state = Rc::new(RefCell::new(State { large_transfers: true, ..State::default() }));
        let disk = Disk { file: File::open(&image_path).unwrap(), state: state.clone(), queue: Vec::new(), delay: false, reads: 0, readonly: false, flush: true };
        let mut mount = ReadMount::start(disk).unwrap();
        let session = loop { if let Some(s) = mount.poll().unwrap() { break s; } };
        let mut session = session.into_writable().ok().unwrap();
        session.open_directory("/").unwrap();
        let SessionEvent::Opened(root, _) = session_event(&mut session) else { panic!("open root") };
        session.unlink(root, "huge_unlink.bin", 123461000, 0).unwrap();
        let mut unlinked = false;
        for _ in 0..500_000 {
            if let Some(ev) = session.poll().unwrap() {
                assert!(matches!(ev, SessionEvent::Unlinked { directory } if directory == root));
                unlinked = true;
                break;
            }
        }
        assert!(unlinked, "multi-tx unlink did not complete");
        session.open_path("/huge_unlink.bin").unwrap();
        let mut not_found = false;
        for _ in 0..10_000 {
            match session.poll() {
                Ok(None) => {}
                Err(Error::NotFound) => { not_found = true; break; }
                Err(e) => panic!("unexpected open error after unlink: {e:?}"),
                Ok(Some(_)) => panic!("unlinked file unexpectedly opened"),
            }
        }
        assert!(not_found);
        session.close(root).unwrap();
        assert!(session.release().is_ok());
        flush_stable_and_fsck(&image_path, &state.borrow().stable);
    }
    assert_eq!(read_sb_free(&image_path), free_initial, "multi-tx unlink must restore all freed data and metadata blocks");
    let _ = std::fs::remove_dir_all(&dir);
}
