use aluminos_block::{cache::Cache,BlockDevice,Completion,Error,Geometry};
use std::{cell::RefCell,rc::Rc,collections::VecDeque};
#[derive(Default)]
struct State {polls:usize,delay:usize,stable:Vec<u8>,volatile:Vec<u8>,writes:usize,reads:usize,flushes:usize,fail:Option<Error>,wrong:bool,readonly:bool,noflush:bool,depth:usize,reverse:bool,fail_submit:usize,max_transfer:u32,read_capacity:usize,fail_read_submit:usize}
struct Device {state:Rc<RefCell<State>>,pending:VecDeque<Completion>}
impl BlockDevice for Device {
    fn prepare_wait(&mut self)->Result<bool,Error>{
        let state=self.state.borrow();
        if let Some(e)=state.fail{return Err(e)}
        Ok(state.delay==0 && !self.pending.is_empty())
    }
    fn geometry(&self)->Geometry{Geometry{sectors:(self.state.borrow().volatile.len()/512) as u64,read_only:self.state.borrow().readonly}}
    fn queue_depth(&self)->usize{self.state.borrow().depth.max(1)}
    fn max_transfer_sectors(&self)->u32{self.state.borrow().max_transfer.max(4)}
    fn supports_flush(&self)->bool{!self.state.borrow().noflush}
    fn try_read(&mut self,s:u64,n:u32)->Result<(),Error>{
        let mut state=self.state.borrow_mut();
        if state.fail_read_submit==state.reads+1{return Err(Error::Device)}
        assert!(self.pending.len()<state.depth.max(1));state.reads+=1;
        let mut data=Vec::with_capacity(state.read_capacity.max(n as usize*512));
        data.extend_from_slice(&state.volatile[s as usize*512..(s+n as u64) as usize*512]);
        self.pending.push_back(Completion::Read{sector:s,data:data.into()});Ok(())
    }
    fn try_write(&mut self,s:u64,b:&[u8])->Result<(),Error>{
        assert!(self.pending.len()<self.queue_depth());
        assert!(self.pending.iter().all(|p|matches!(p,Completion::Write{sector,sectors} if *sector+u64::from(*sectors)<=s || s+(b.len()/512) as u64<=*sector)));
        let mut state=self.state.borrow_mut();
        if state.fail_submit!=0&&state.writes+1==state.fail_submit{return Err(Error::Device)}
        state.writes+=1;
        state.volatile[s as usize*512..s as usize*512+b.len()].copy_from_slice(b);
        self.pending.push_back(Completion::Write{sector:s,sectors:(b.len()/512) as u32});Ok(())
    }
    fn try_flush(&mut self)->Result<(),Error>{
        assert!(self.pending.is_empty());
        let mut state=self.state.borrow_mut();state.flushes+=1;
        if state.fail.is_none(){state.stable=state.volatile.clone()}
        self.pending.push_back(Completion::Flush);Ok(())
    }
    fn poll(&mut self)->Result<Option<Completion>,Error>{
        let mut state=self.state.borrow_mut();state.polls+=1;
        if state.delay>0{state.delay-=1;return Ok(None)}
        if let Some(e)=state.fail{return Err(e)}
        if state.wrong&&!self.pending.is_empty(){return Ok(Some(Completion::Flush))}
        Ok(if state.reverse{self.pending.pop_back()}else{self.pending.pop_front()})
    }
}
fn setup()->(Cache<Device>,Rc<RefCell<State>>){
    let state=Rc::new(RefCell::new(State{stable:vec![0;16384],volatile:vec![0;16384],..State::default()}));
    let cache=Cache::new(Device{state:state.clone(),pending:VecDeque::new()},2048).ok().unwrap();(cache,state)
}
fn complete(c:&mut Cache<Device>)->Result<Completion,Error>{for _ in 0..100{if let Some(done)=c.poll()?{return Ok(done)}}panic!("unbounded cache operation")}
fn write(c:&mut Cache<Device>,s:u64,n:usize,value:u8){c.try_write(s,&vec![value;n*512]).unwrap();assert_eq!(complete(c),Ok(Completion::Write{sector:s,sectors:n as u32}));}
fn read(c:&mut Cache<Device>,s:u64,n:u32)->Vec<u8>{c.try_read(s,n).unwrap();let Completion::Read{sector,data}=complete(c).unwrap() else{panic!()};assert_eq!(sector,s);data.into_vec().unwrap()}
fn retained_read(c:&mut Cache<Device>,s:u64,n:u32)->aluminos_block::ReadBuffer{
    c.try_read(s,n).unwrap();let Completion::Read{sector,data}=complete(c).unwrap() else{panic!()};assert_eq!(sector,s);data
}
#[test]
fn shared_hits_survive_invalidation_eviction_and_private_mutation(){
    let (mut c,s)=setup();s.borrow_mut().volatile[..2048].fill(5);
    let original=retained_read(&mut c,0,4);
    let hit=retained_read(&mut c,1,1);
    assert_eq!(hit.as_ptr(),original.as_ptr().wrapping_add(512));
    assert_eq!(hit.capacity(),2048);assert_eq!(c.clean_bytes(),2048);
    let mut private=hit.into_vec().unwrap();private.fill(9);
    assert_eq!(retained_read(&mut c,1,1).as_ref(),&[5;512]);
    write(&mut c,1,1,7);assert_eq!(c.clean_bytes(),0);
    assert_eq!(original.as_ref(),&[5;2048]);
    assert_eq!(read(&mut c,1,1),vec![7;512]);
    let retained=retained_read(&mut c,1,1);
    for sector in [8,12,16,20]{read(&mut c,sector,1);}
    assert_eq!(retained.as_ref(),&[7;512]);
    assert_eq!(c.stats().cache_assembly_bytes,0);
    assert!(c.stats().cache_shared_bytes>=1024);
    assert!(c.stats().cache_hit_bytes>=2048);
}
#[test]
fn adjacent_cached_extents_assemble_only_the_requested_bytes(){
    let (mut c,s)=setup();s.borrow_mut().volatile[..512].fill(1);s.borrow_mut().volatile[512..1024].fill(2);
    let a=retained_read(&mut c,0,1);let b=retained_read(&mut c,1,1);
    let combined=retained_read(&mut c,0,2);
    assert_eq!(&combined[..512],a.as_ref());assert_eq!(&combined[512..],b.as_ref());
    assert_eq!(s.borrow().reads,2);assert_eq!(c.stats().cache_assembly_bytes,1024);
    assert_eq!(c.stats().cache_adopted_bytes,1024);
}
#[test]
fn write_allocation_hits_the_cache_without_counting_a_device_read() {
    let (mut c, _) = setup();
    write(&mut c, 1, 1, 7);
    c.try_flush().unwrap();
    assert_eq!(complete(&mut c), Ok(Completion::Flush));
    assert_eq!(read(&mut c, 1, 1), vec![7; 512]);
    assert_eq!(c.stats().device_read_bytes, 0);
    assert_eq!(c.stats().cache_adopted_bytes, 0);
    read(&mut c, 3, 1);
    assert_eq!(c.stats().device_read_bytes, 512);
    assert_eq!(c.stats().cache_adopted_bytes, 512);
}
#[test]
fn volatile_completion_coalesces_but_only_flush_proves_durability(){
    let (mut c,s)=setup();write(&mut c,1,1,1);write(&mut c,1,1,2);
    assert_eq!(c.dirty_bytes(),512);assert_eq!(c.stats().coalesced,1);assert_eq!(s.borrow().writes,0);
    assert!(s.borrow().stable.iter().all(|&b|b==0));assert!(c.into_inner().is_err());
    let (mut c,s)=setup();write(&mut c,1,1,1);write(&mut c,1,1,2);
    c.try_flush().unwrap();assert_eq!(c.try_write(4,&[0;512]),Err(Error::Busy));
    assert_eq!(complete(&mut c),Ok(Completion::Flush));assert_eq!(s.borrow().writes,1);
    assert_eq!(&s.borrow().stable[512..1024],&[2;512]);assert_eq!(c.dirty_bytes(),0);assert!(c.into_inner().is_ok());
}
#[test]
fn overlapping_writes_keep_order_and_reads_observe_latest_bytes(){
    let (mut c,s)=setup();write(&mut c,0,2,1);write(&mut c,1,1,2);write(&mut c,0,2,3);
    assert_eq!(c.stats().coalesced,0);assert!(c.stats().peak_dirty_bytes<=2048);
    assert_eq!(read(&mut c,0,2),vec![3;1024]);assert!(s.borrow().stable.iter().all(|&b|b==0));
    c.try_flush().unwrap();assert_eq!(complete(&mut c),Ok(Completion::Flush));assert_eq!(&s.borrow().stable[..1024],&[3;1024]);
}
#[test]
fn read_cache_hits_subranges_and_invalidates_only_overlapping_writes(){
    let (mut c,s)=setup();assert_eq!(read(&mut c,0,4),vec![0;2048]);assert_eq!(read(&mut c,1,1),vec![0;512]);
    assert_eq!(s.borrow().reads,1);write(&mut c,8,1,8);assert_eq!(read(&mut c,2,1),vec![0;512]);
    assert_eq!(s.borrow().writes,0);write(&mut c,1,1,9);
    // Fully-covered RAW read is served directly from the dirty buffer without
    // forcing a device write or device read.
    assert_eq!(read(&mut c,1,1),vec![9;512]);
    assert_eq!(s.borrow().reads,1);assert_eq!(s.borrow().writes,0);assert_eq!(c.stats().read_hits,3);
    let stats=c.stats();assert_eq!(stats.device_reads,1);assert_eq!(stats.device_read_bytes,2048);
    assert_eq!(stats.cache_hit_bytes,1536);assert_eq!(stats.device_write_bytes,0);
    assert_eq!(stats.peak_clean_bytes,2048);
    assert_eq!(c.try_read(32,1),Err(Error::Bounds));assert_eq!(c.stats(),stats);
}
#[test]
fn errors_never_publish_a_flush_or_allow_further_io(){
    for fail_on_flush in [false,true]{
        let (mut c,s)=setup();write(&mut c,1,1,7);
        if fail_on_flush {assert_eq!(read(&mut c,1,1),vec![7;512]);}
        s.borrow_mut().fail=Some(Error::Timeout);c.try_flush().unwrap();
        assert_eq!(complete(&mut c),Err(Error::Timeout));assert_eq!(c.poll(),Err(Error::Timeout));
        assert_eq!(c.try_read(0,1),Err(Error::Timeout));assert!(s.borrow().stable.iter().all(|&b|b==0));assert!(c.into_inner().is_err());
    }
}
#[test]
fn corrupt_completion_and_failed_admission_preserve_owned_dirty_data(){
    let (mut c,s)=setup();write(&mut c,0,1,3);
    assert_eq!(c.try_write(32,&[4;512]),Err(Error::Bounds));assert_eq!(c.try_read(u64::MAX,1),Err(Error::Bounds));
    assert_eq!(c.dirty_bytes(),512);assert_eq!(s.borrow().writes,0);
    s.borrow_mut().wrong=true;c.try_flush().unwrap();assert_eq!(complete(&mut c),Err(Error::Device));assert_eq!(c.dirty_bytes(),512);
}
#[test]
fn cache_pressure_is_bounded_and_all_acknowledged_writes_survive_flush(){
    let (mut c,s)=setup();
    for i in 0..100 {write(&mut c,i%32,1,i as u8);assert!(c.dirty_bytes()<=2048)}
    c.try_flush().unwrap();assert_eq!(complete(&mut c),Ok(Completion::Flush));
    let mut expected=vec![0;16384];for i in 0..100{expected[(i%32)*512..(i%32+1)*512].fill(i as u8)}
    assert_eq!(s.borrow().stable,expected);assert!(c.stats().peak_dirty_bytes<=2048);
}

#[test]
fn power_cuts_at_every_flush_poll_keep_prior_durable_data() {
    for cut in 0..12 {
        let (mut c,s)=setup();write(&mut c,0,1,1);c.try_flush().unwrap();assert_eq!(complete(&mut c),Ok(Completion::Flush));
        write(&mut c,0,1,2);write(&mut c,1,1,3);c.try_flush().unwrap();
        let mut acknowledged=false;
        for _ in 0..cut {if c.poll().unwrap()==Some(Completion::Flush){acknowledged=true;break}}
        drop(c); // Lose software cache and hardware volatile writes.
        let mut state=s.borrow_mut();state.volatile=state.stable.clone();
        if acknowledged {assert_eq!(&state.stable[..512],&[2;512]);assert_eq!(&state.stable[512..1024],&[3;512]);}
        else {assert!(state.stable[..512]==[1;512]||state.stable[..512]==[2;512]);}
        assert!(state.stable[1024..].iter().all(|&b|b==0));
    }
}
#[test]
fn constructor_readonly_and_copied_payload_contract() {
    let (c,s)=setup();let device=c.into_inner().ok().unwrap();s.borrow_mut().noflush=true;
    let device=Cache::new(device,2048).err().unwrap();assert_eq!(s.borrow().writes,0);
    s.borrow_mut().noflush=false;let device=Cache::new(device,1024).err().unwrap();
    let mut c=Cache::new(device,2048).ok().unwrap();s.borrow_mut().readonly=true;
    assert_eq!(c.try_write(0,&[1;512]),Err(Error::ReadOnly));assert_eq!(c.dirty_bytes(),0);
    s.borrow_mut().readonly=false;let mut bytes=[4;512];c.try_write(0,&bytes).unwrap();bytes.fill(9);
    assert_eq!(c.try_read(0,1),Err(Error::Busy));complete(&mut c).unwrap();assert_eq!(read(&mut c,0,1),vec![4;512]);
}

#[test]
fn read_lru_is_bounded_and_refreshes_the_used_range(){
    let (mut c,s)=setup();for sector in [0,4,8,12]{read(&mut c,sector,1);}
    assert_eq!(c.clean_bytes(),2048);assert_eq!(s.borrow().reads,4);
    read(&mut c,0,1);read(&mut c,16,1);assert_eq!(c.clean_bytes(),2048);
    read(&mut c,0,1);assert_eq!(s.borrow().reads,5); // Refreshed entry survived.
    read(&mut c,4,1);assert_eq!(s.borrow().reads,6); // Least recently used evicted.
    write(&mut c,0,1,7);assert_eq!(c.clean_bytes(),1536);
    assert_eq!(read(&mut c,0,1),vec![7;512]);assert!(c.clean_bytes()<=2048);
}

#[test]
fn disjoint_writeback_uses_device_queue_and_accepts_reverse_completions(){
    let (mut c,s)=setup();s.borrow_mut().depth=4;s.borrow_mut().reverse=true;s.borrow_mut().delay=1;
    // Non-contiguous sectors stay separate and issue in parallel across device depth.
    for i in 0..4u64{write(&mut c,i*2,1,i as u8+1)}
    c.try_flush().unwrap();assert_eq!(c.poll(),Ok(None));assert_eq!(s.borrow().writes,4);
    assert_eq!(s.borrow().flushes,0);assert_eq!(c.stats().peak_device_writes,4);
    for _ in 0..3{assert_eq!(c.poll(),Ok(None));assert_eq!(s.borrow().flushes,0);}
    assert_eq!(c.poll(),Ok(None));assert_eq!(s.borrow().flushes,1);
    assert_eq!(complete(&mut c),Ok(Completion::Flush));
    for i in 0..4{assert_eq!(&s.borrow().stable[i*2*512..(i*2+1)*512],vec![i as u8+1;512]);}
}

#[test]
fn contiguous_dirty_writes_merge_into_single_device_command(){
    let (mut c,s)=setup();s.borrow_mut().depth=4;
    for sector in 0..4u64{write(&mut c,sector,1,sector as u8+10)}
    c.try_flush().unwrap();
    assert_eq!(complete(&mut c),Ok(Completion::Flush));
    assert_eq!(s.borrow().writes,1);
    assert_eq!(c.stats().merged_writes,3);
    for sector in 0..4{assert_eq!(&s.borrow().stable[sector*512..(sector+1)*512],vec![sector as u8+10;512]);}
}
#[test]
fn overlapping_ranges_form_separate_batches_even_with_reverse_completion(){
    let (mut c,s)=setup();s.borrow_mut().depth=4;s.borrow_mut().reverse=true;
    write(&mut c,0,1,1);write(&mut c,2,1,2);write(&mut c,0,2,3);
    c.try_flush().unwrap();assert_eq!(c.poll(),Ok(None));assert_eq!(s.borrow().writes,2);
    assert_eq!(complete(&mut c),Ok(Completion::Flush));
    assert_eq!(&s.borrow().stable[..1024],&[3;1024]);assert_eq!(&s.borrow().stable[1024..1536],&[2;512]);
}
#[test]
fn partial_batch_submission_failure_is_terminal_without_flush_or_release(){
    let (mut c,s)=setup();s.borrow_mut().depth=4;s.borrow_mut().fail_submit=3;
    for i in 0..4u64{write(&mut c,i*2,1,7)}
    c.try_flush().unwrap();assert_eq!(c.poll(),Err(Error::Device));
    assert_eq!(s.borrow().writes,2);assert_eq!(s.borrow().flushes,0);assert_eq!(c.dirty_bytes(),2048);
    assert_eq!(c.poll(),Err(Error::Device));assert!(c.into_inner().is_err());
}

#[test]
fn unrelated_cache_miss_does_not_force_buffered_writes_to_device() {
    let (mut c,s)=setup();
    write(&mut c,8,1,1);
    assert_eq!(read(&mut c,0,1),vec![0;512]);
    assert_eq!(s.borrow().writes,0);
    assert_eq!(c.dirty_bytes(),512);
    write(&mut c,8,1,2);
    assert_eq!(c.stats().coalesced,1);
    assert_eq!(read(&mut c,8,1),vec![2;512]);
    assert_eq!(s.borrow().writes,0);
    assert!(s.borrow().stable.iter().all(|&b|b==0));
    c.try_flush().unwrap();
    assert_eq!(complete(&mut c),Ok(Completion::Flush));
    assert_eq!(s.borrow().writes,1);
    assert_eq!(&s.borrow().stable[4096..4608],&[2;512]);
}

#[test]
fn clean_metadata_survives_large_data_read_and_budget_eviction(){
    let state=Rc::new(RefCell::new(State{stable:vec![0;512*512],volatile:vec![0;512*512],max_transfer:128,..State::default()}));
    let device=Device{state:state.clone(),pending:VecDeque::new()};
    let mut c=Cache::with_limits(device,65536,131072).ok().unwrap();
    read(&mut c,0,8);                 // hot 4 KiB metadata
    read(&mut c,128,128);             // 64 KiB data
    read(&mut c,0,8);                 // still cached
    assert_eq!(state.borrow().reads,2);
    assert!(c.clean_bytes()<=131072);
    read(&mut c,256,128);            // another large range, evicts oldest data
    assert!(c.clean_bytes()<=131072);
    read(&mut c,384,128);            // fills data tier; protected 4 KiB metadata survives!
    read(&mut c,0,8);
    assert_eq!(state.borrow().reads,4);
    assert!(c.stats().peak_clean_bytes<=131072);
}

#[test]
fn oversized_clean_admission_preserves_completion_and_overlap_invalidation(){
    let state=Rc::new(RefCell::new(State{stable:vec![0;512*256],volatile:vec![0;512*256],max_transfer:128,..State::default()}));
    let device=Device{state:state.clone(),pending:VecDeque::new()};
    let mut c=Cache::with_limits(device,65536,4096).ok().unwrap();
    assert_eq!(read(&mut c,128,128).len(),65536); // cannot fit clean budget
    assert_eq!(c.clean_bytes(),0);
    read(&mut c,0,8);
    assert_eq!(c.clean_bytes(),4096);
    write(&mut c,1,1,7);
    assert_eq!(c.clean_bytes(),0); // overlapping cached metadata invalidated
    assert_eq!(read(&mut c,1,1),vec![7;512]);
    assert!(c.stats().peak_clean_bytes<=4096);
}

#[test]
fn newly_submitted_read_observes_ready_completion_without_extra_turn() {
    let (mut cache,state)=setup();
    cache.try_read(0,1).unwrap();
    assert!(matches!(cache.poll().unwrap(),Some(Completion::Read{sector:0,data}) if data==vec![0;512]));
    assert_eq!(state.borrow().reads,1);assert_eq!(state.borrow().polls,1);
}
#[test]
fn pending_read_is_observed_only_once_per_poll() {
    let (mut cache,state)=setup();state.borrow_mut().delay=2;
    cache.try_read(0,1).unwrap();
    for expected in 1..=2 {assert_eq!(cache.poll().unwrap(),None);assert_eq!(state.borrow().polls,expected);}
    assert!(matches!(cache.poll().unwrap(),Some(Completion::Read{..})));
    assert_eq!(state.borrow().reads,1);assert_eq!(state.borrow().polls,3);
}

#[test]
fn clean_range_capacity_is_independent_of_dirty_queue_depth() {
    let state=Rc::new(RefCell::new(State{stable:vec![0;512*2048],volatile:vec![0;512*2048],max_transfer:128,..State::default()}));
    let device=Device{state:state.clone(),pending:VecDeque::new()};
    let mut cache=Cache::with_limits(device,65536,1024*1024).ok().unwrap();
    for sector in (0..1024).step_by(8) {read(&mut cache,sector,8);}
    assert_eq!(state.borrow().reads,128);
    // Sixteen separately fetched pages satisfy one larger read, including the
    // oldest page after more than 64 distinct cached ranges.
    assert_eq!(read(&mut cache,0,128),vec![0;65536]);
    assert_eq!(state.borrow().reads,128);
    write(&mut cache,7,2,9);
    let data=read(&mut cache,0,128);
    assert_eq!(&data[7*512..9*512],&vec![9;1024]);
    assert_eq!(state.borrow().reads,129);
    assert_eq!(read(&mut cache,0,128),data);assert_eq!(state.borrow().reads,129);
    assert!(cache.clean_bytes()<=1024*1024);
}

#[test]
fn cache_charges_capacity_and_rejects_oversized_backing_without_losing_read(){
    let (mut c,s)=setup();s.borrow_mut().read_capacity=2048;
    let bytes=retained_read(&mut c,0,1);
    assert_eq!(bytes.len(),512);assert_eq!(c.clean_bytes(),2048);
    assert_eq!(retained_read(&mut c,0,1).as_ptr(),bytes.as_ptr());
    s.borrow_mut().read_capacity=4096;
    let oversized=retained_read(&mut c,4,1);assert_eq!(oversized.len(),512);
    assert_eq!(c.clean_bytes(),2048);
    retained_read(&mut c,4,1);assert_eq!(s.borrow().reads,3);
    assert_eq!(retained_read(&mut c,0,1).as_ptr(),bytes.as_ptr());
}

#[test]
fn independent_reads_fill_the_queue_and_retire_out_of_order(){
    let (mut c,s)=setup();s.borrow_mut().depth=4;s.borrow_mut().reverse=true;s.borrow_mut().delay=1;
    assert_eq!(c.queue_depth(),4);assert_eq!(c.read_queue_depth(),4);
    for sector in 0..4 {s.borrow_mut().volatile[sector*512..(sector+1)*512].fill(sector as u8);c.try_read(sector as u64,1).unwrap();}
    assert_eq!(c.try_read(8,1),Err(Error::Busy));
    // Overlapping write is still rejected (WAR), while non-overlapping write is allowed concurrently.
    assert_eq!(c.try_write(0,&[1;512]),Err(Error::Busy));
    assert_eq!(c.poll(),Ok(None));assert_eq!(s.borrow().reads,4);assert_eq!(c.stats().peak_device_reads,4);
    for sector in (0..4).rev(){let Completion::Read{sector:found,data}=complete(&mut c).unwrap()else{panic!()};assert_eq!(found,sector);assert_eq!(data,vec![sector as u8;512]);}
    assert_eq!(s.borrow().polls,5);
    c.try_flush().unwrap();assert_eq!(complete(&mut c),Ok(Completion::Flush));assert!(c.into_inner().is_ok());
}
#[test]
fn pending_miss_does_not_block_an_independent_cached_hit(){
    let (mut c,s)=setup();s.borrow_mut().depth=4;
    read(&mut c,8,1);let polls=s.borrow().polls;
    s.borrow_mut().delay=2;c.try_read(0,1).unwrap();c.try_read(8,1).unwrap();
    let Completion::Read{sector,data}=c.poll().unwrap().unwrap()else{panic!()};assert_eq!(sector,8);assert_eq!(data,vec![0;512]);
    assert_eq!(s.borrow().polls,polls);assert_eq!(c.try_write(0,&[1;512]),Err(Error::Busy));
    assert!(matches!(complete(&mut c),Ok(Completion::Read{sector:0,..})));
}
#[test]
fn concurrent_non_overlapping_reads_and_dirty_raw_hits_do_not_stall(){
    let (mut c,s)=setup();s.borrow_mut().depth=4;
    write(&mut c,8,1,7);c.try_read(0,2).unwrap();
    assert_eq!(c.try_read(1,2),Err(Error::Busy));
    // Fully covered RAW read succeeds immediately even while another read is in flight.
    c.try_read(8,1).unwrap();
    c.try_read(4,1).unwrap();
    let Completion::Read{sector:8,data}=c.poll().unwrap().unwrap() else {panic!()};
    assert_eq!(data,vec![7;512]);
    assert_eq!(s.borrow().writes,0);
    complete(&mut c).unwrap();
    complete(&mut c).unwrap();
    assert_eq!(s.borrow().writes,0);
}

#[test]
fn prepare_wait_delegates_to_device_irq_for_in_flight_writes_and_flushes(){
    let (mut c,s)=setup();s.borrow_mut().depth=4;
    write(&mut c,0,1,9);
    s.borrow_mut().delay=2;
    c.try_flush().unwrap();
    assert_eq!(c.prepare_wait(),Ok(true)); // dirty write not submitted yet
    assert_eq!(c.poll(),Ok(None)); // submits write
    assert_eq!(c.prepare_wait(),Ok(false)); // write is in flight -> IRQ park!
    s.borrow_mut().delay=0;
    assert_eq!(c.prepare_wait(),Ok(true)); // completion ready
    assert_eq!(c.poll(),Ok(None)); // retires write & submits flush
    s.borrow_mut().delay=2;
    assert_eq!(c.prepare_wait(),Ok(false)); // flush is in flight -> IRQ park!
    s.borrow_mut().delay=0;
    assert_eq!(c.prepare_wait(),Ok(true));
    assert_eq!(c.poll(),Ok(Some(Completion::Flush)));
}
#[test]
fn partial_read_submission_and_bad_completion_quarantine_the_owner(){
    for submission in [true,false]{
        let (mut c,s)=setup();s.borrow_mut().depth=4;
        if submission{s.borrow_mut().fail_read_submit=3}else{s.borrow_mut().wrong=true}
        for sector in 0..4{c.try_read(sector,1).unwrap();}
        assert_eq!(c.poll(),Err(Error::Device));let polls=s.borrow().polls;
        assert_eq!(c.poll(),Err(Error::Device));assert_eq!(s.borrow().polls,polls);
        assert_eq!(c.try_read(8,1),Err(Error::Device));assert_eq!(c.try_write(8,&[1;512]),Err(Error::Device));assert!(c.into_inner().is_err());
    }
}

#[test]
fn arm_recheck_preserves_software_and_cached_progress(){
    let (mut c,s)=setup();
    c.try_read(0,1).unwrap();
    assert_eq!(c.prepare_wait(),Ok(true)); // not submitted
    s.borrow_mut().delay=2;
    assert_eq!(c.poll(),Ok(None));
    assert_eq!(c.prepare_wait(),Ok(false)); // actual transport wait
    s.borrow_mut().delay=0; // completion races with arm
    assert_eq!(c.prepare_wait(),Ok(true));
    assert!(matches!(c.poll(),Ok(Some(Completion::Read{..}))));
    c.try_read(0,1).unwrap();
    assert_eq!(c.prepare_wait(),Ok(true)); // cached, no interrupt
    assert!(matches!(c.poll(),Ok(Some(Completion::Read{..}))));
    c.try_read(2,1).unwrap();s.borrow_mut().delay=1;
    assert_eq!(c.poll(),Ok(None));
    s.borrow_mut().fail=Some(Error::Device);
    assert_eq!(c.prepare_wait(),Err(Error::Device));
}

#[test]
fn partial_demand_reads_only_missing_boundary_span(){
    let (mut c,s)=setup();
    for (i,b) in s.borrow_mut().volatile.iter_mut().enumerate(){*b=(i/512) as u8;}
    read(&mut c,0,1);read(&mut c,3,1);
    let before=c.stats().device_read_bytes;
    let data=read(&mut c,0,4);
    for sector in 0..4 {assert_eq!(&data[sector*512..(sector+1)*512],vec![sector as u8;512]);}
    assert_eq!(c.stats().device_read_bytes-before,1024);
    assert!(c.clean_bytes()<=2048);
    write(&mut c,0,1,99);
    assert_eq!(read(&mut c,0,4)[..512],vec![99;512]);
}

#[test]
fn dirty_raw_single_buffer_hits_are_zero_copy_shared() {
    let (mut c, s) = setup();
    write(&mut c, 4, 2, 0x77);
    let hit1 = retained_read(&mut c, 4, 2);
    let hit2 = retained_read(&mut c, 5, 1);
    // Both RAW hits share the exact same underlying dirty ReadBuffer allocation.
    assert_eq!(hit2.as_ptr(), hit1.as_ptr().wrapping_add(512));
    assert_eq!(hit1.strong_count(), 3); // dirty buffer + hit1 + hit2
    assert_eq!(hit2.strong_count(), 3);
    assert_eq!(hit1.as_ref(), &[0x77; 1024]);
    assert_eq!(hit2.as_ref(), &[0x77; 512]);
    assert_eq!(s.borrow().reads, 0);
    assert_eq!(s.borrow().writes, 0);
    assert_eq!(c.stats().cache_assembly_bytes, 0);
    assert!(c.stats().cache_shared_bytes >= 1536);

    // Partial newer overwrite forces multi-buffer overlay and returns exact latest bytes.
    write(&mut c, 5, 1, 0x88);
    let mixed = retained_read(&mut c, 4, 2);
    assert_eq!(&mixed[..512], &[0x77; 512]);
    assert_eq!(&mixed[512..], &[0x88; 512]);
    // Existing immutable views remain unaffected.
    assert_eq!(hit2.as_ref(), &[0x77; 512]);
}

struct MockDmaFolio {
    phys: u64,
    bytes: Vec<u8>,
}

impl aluminos_block::SharedPages for MockDmaFolio {
    fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
    fn capacity_bytes(&self) -> usize {
        self.bytes.len()
    }
    fn phys_addr(&self) -> Option<u64> {
        Some(self.phys)
    }
}

impl aluminos_block::DmaTarget for MockDmaFolio {
    fn dma_phys_addr(&self) -> u64 {
        self.phys
    }
    fn as_bytes_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
    fn into_shared(self: Box<Self>) -> std::sync::Arc<dyn aluminos_block::SharedPages> {
        let arc: std::sync::Arc<Self> = std::sync::Arc::from(self);
        arc
    }
}

struct DirectDmaDevice {
    disk: Vec<u8>,
    pending: VecDeque<Completion>,
    direct_reads: usize,
    bounce_reads: usize,
}

impl DirectDmaDevice {
    fn new(sectors: usize) -> Self {
        let mut disk = vec![0u8; sectors * 512];
        for (i, chunk) in disk.chunks_exact_mut(512).enumerate() {
            chunk.fill((i as u8).wrapping_add(1));
        }
        Self {
            disk,
            pending: VecDeque::new(),
            direct_reads: 0,
            bounce_reads: 0,
        }
    }
}

impl BlockDevice for DirectDmaDevice {
    fn geometry(&self) -> Geometry {
        Geometry {
            sectors: (self.disk.len() / 512) as u64,
            read_only: false,
        }
    }
    fn queue_depth(&self) -> usize {
        8
    }
    fn max_transfer_sectors(&self) -> u32 {
        16
    }
    fn supports_flush(&self) -> bool {
        true
    }
    fn supports_direct_read(&self) -> bool {
        true
    }
    fn try_read(&mut self, sector: u64, sectors: u32) -> Result<(), Error> {
        self.bounce_reads += 1;
        let off = sector as usize * 512;
        let len = sectors as usize * 512;
        let data = self.disk[off..off + len].to_vec();
        self.pending.push_back(Completion::Read {
            sector,
            data: data.into(),
        });
        Ok(())
    }
    fn try_read_into(
        &mut self,
        sector: u64,
        mut dst: aluminos_block::DmaPageSpan,
    ) -> Result<(), Error> {
        self.direct_reads += 1;
        let off = sector as usize * 512;
        let len = dst.len();
        dst.as_bytes_mut().copy_from_slice(&self.disk[off..off + len]);
        let buf = dst.into_read_buffer()?;
        self.pending.push_back(Completion::Read { sector, data: buf });
        Ok(())
    }
    fn try_write(&mut self, sector: u64, data: &[u8]) -> Result<(), Error> {
        let off = sector as usize * 512;
        self.disk[off..off + data.len()].copy_from_slice(data);
        self.pending.push_back(Completion::Write {
            sector,
            sectors: (data.len() / 512) as u32,
        });
        Ok(())
    }
    fn try_flush(&mut self) -> Result<(), Error> {
        self.pending.push_back(Completion::Flush);
        Ok(())
    }
    fn poll(&mut self) -> Result<Option<Completion>, Error> {
        Ok(self.pending.pop_front())
    }
}

#[test]
fn direct_dma_read_through_cache_partition_scheduler_is_zero_copy() {
    use aluminos_block::{DmaPageSpan, partition::Partition, sched::Scheduler};

    // Non-DMA transport rejects try_read_into cleanly without mutating cache state.
    let (mut plain, _) = setup();
    assert!(!plain.supports_direct_read());
    let folio = Box::new(MockDmaFolio {
        phys: 0x4000_0000,
        bytes: vec![0u8; 4096],
    });
    let span = DmaPageSpan::new(folio, 4096).unwrap();
    assert_eq!(plain.try_read_into(0, span), Err(Error::Unsupported));

    // Full stack: Cache -> Partition (offset 8) -> Scheduler -> DirectDmaDevice.
    let dev = DirectDmaDevice::new(64);
    let sched = Scheduler::new(dev);
    let part = Partition::new(sched, 8, 32).ok().unwrap();
    let mut cache = Cache::with_limits(part, 16384, 65536).ok().unwrap();
    assert!(cache.supports_direct_read());

    let folio = Box::new(MockDmaFolio {
        phys: 0x8000_0000,
        bytes: vec![0u8; 4096],
    });
    let folio_ptr = folio.bytes.as_ptr();
    let span = DmaPageSpan::new(folio, 4096).unwrap();
    cache.try_read_into(0, span).unwrap();

    let Completion::Read { sector, data } = cache.poll().unwrap().unwrap() else {
        panic!("expected direct DMA completion");
    };
    assert_eq!(sector, 0);
    assert!(data.is_page_backed());
    // Exact same virtual pointer and physical address as caller's folio!
    assert_eq!(data.as_ptr(), folio_ptr);
    assert_eq!(data.phys_addr(), Some(0x8000_0000));
    // Cache adopted the Arc<dyn SharedPages> with zero copy -> refcount == 2!
    assert_eq!(data.strong_count(), 2);
    // Partition starts at physical sector 8 -> sector 0 has fill byte 9.
    assert_eq!(&data[..512], &[9u8; 512]);
    assert_eq!(&data[3584..4096], &[16u8; 512]);
    assert_eq!(cache.stats().direct_dma_reads, 1);
    assert_eq!(cache.stats().direct_dma_read_bytes, 4096);
    assert_eq!(cache.stats().cache_adopted_bytes, 4096);

    // Subsequent subrange cache hit shares the exact same physical pages!
    cache.try_read(2, 2).unwrap();
    let Completion::Read {
        sector: hit_sector,
        data: hit,
    } = cache.poll().unwrap().unwrap()
    else {
        panic!("expected cached hit");
    };
    assert_eq!(hit_sector, 2);
    assert_eq!(hit.as_ptr(), folio_ptr.wrapping_add(1024));
    assert_eq!(hit.phys_addr(), Some(0x8000_0400));
    assert_eq!(data.strong_count(), 3); // cache + data + hit
    assert_eq!(hit.strong_count(), 3);
    assert_eq!(&hit[..512], &[11u8; 512]);
    assert_eq!(cache.stats().direct_dma_reads, 1);
    assert_eq!(cache.stats().device_reads, 1);
    assert_eq!(cache.stats().cache_assembly_bytes, 0);
}

#[test]
fn cache_with_direct_allocator_automatically_uses_zero_copy_on_page_aligned_reads() {
    use aluminos_block::{DmaPageSpan, partition::Partition, sched::Scheduler};

    fn test_alloc(sectors: u32) -> Option<DmaPageSpan> {
        let bytes = sectors as usize * 512;
        if bytes == 0 || bytes % 4096 != 0 {
            return None;
        }
        let folio = Box::new(MockDmaFolio {
            phys: 0x9000_0000,
            bytes: vec![0u8; bytes],
        });
        DmaPageSpan::new(folio, bytes).ok()
    }

    let dev = DirectDmaDevice::new(64);
    let sched = Scheduler::new(dev);
    let part = Partition::new(sched, 8, 32).ok().unwrap();
    let mut cache = Cache::with_limits(part, 16384, 65536)
        .ok()
        .unwrap()
        .with_direct_allocator(test_alloc);

    // Ordinary `try_read(0, 8)` (4 KiB page-aligned) automatically takes the direct DMA path!
    cache.try_read(0, 8).unwrap();
    let Completion::Read { sector, data } = cache.poll().unwrap().unwrap() else {
        panic!("expected automatic direct DMA completion");
    };
    assert_eq!(sector, 0);
    assert!(data.is_page_backed());
    assert_eq!(data.phys_addr(), Some(0x9000_0000));
    assert_eq!(&data[..512], &[9u8; 512]);
    assert_eq!(cache.stats().direct_dma_reads, 1);
    assert_eq!(cache.stats().direct_dma_read_bytes, 4096);

    // Sub-page read (`1` sector) falls back to normal try_read without panicking.
    cache.try_read(16, 1).unwrap();
    let Completion::Read { sector, data } = cache.poll().unwrap().unwrap() else {
        panic!("expected normal read completion");
    };
    assert_eq!(sector, 16);
    assert!(!data.is_page_backed());
    assert_eq!(cache.stats().direct_dma_reads, 1);
    assert_eq!(cache.stats().device_reads, 2);
}

#[test]
fn multi_write_pipelining_uses_device_queue_depth_and_guards_overlap() {
    let (mut c, s) = setup();
    s.borrow_mut().depth = 4;
    assert_eq!(c.queue_depth(), 4);
    for i in 0..4u64 {
        c.try_write(i * 2, &[i as u8 + 1; 512]).unwrap();
    }
    // Queue full at depth 4; overlapping sector also rejected.
    assert_eq!(c.try_write(16, &[9; 512]), Err(Error::Busy));
    assert_eq!(complete(&mut c), Ok(Completion::Write { sector: 0, sectors: 1 }));
    // Slot freed, but overlapping sector 2 is still pending.
    assert_eq!(c.try_write(2, &[7; 512]), Err(Error::Busy));
    for i in 1..4u64 {
        assert_eq!(complete(&mut c), Ok(Completion::Write { sector: i * 2, sectors: 1 }));
    }
    c.try_flush().unwrap();
    assert_eq!(complete(&mut c), Ok(Completion::Flush));
    for i in 0..4u64 {
        assert_eq!(s.borrow().stable[(i * 2) as usize * 512], i as u8 + 1);
    }
    assert!(c.into_inner().is_ok());
}

#[test]
fn batched_contiguous_pending_writes_merge_into_one_device_write() {
    let (mut c, s) = setup();
    s.borrow_mut().depth = 4;
    // Queue 4 contiguous sectors BEFORE polling: Cache must accept all 4 into
    // `dirty` without prematurely draining 1-by-1 while dirty budget has room.
    for sector in 0..4u64 {
        c.try_write(sector, &[sector as u8 + 10; 512]).unwrap();
    }
    for sector in 0..4u64 {
        assert_eq!(
            complete(&mut c),
            Ok(Completion::Write { sector, sectors: 1 })
        );
    }
    assert_eq!(s.borrow().writes, 0, "contiguous batch should stay merged in dirty until flush/threshold");
    c.try_flush().unwrap();
    assert_eq!(complete(&mut c), Ok(Completion::Flush));
    assert_eq!(s.borrow().writes, 1, "entire contiguous batch must merge into 1 device write");
    assert_eq!(c.stats().merged_writes, 3);
}

#[test]
fn write_completion_populates_clean_cache_for_post_flush_reads() {
    let (mut c, s) = setup();
    write(&mut c, 4, 2, 0x3c);
    c.try_flush().unwrap();
    assert_eq!(complete(&mut c), Ok(Completion::Flush));
    assert_eq!(s.borrow().writes, 1);
    assert_eq!(s.borrow().reads, 0);
    // Reading the flushed metadata range hits the write-allocated Clean cache with 0 device reads.
    assert_eq!(read(&mut c, 4, 2), vec![0x3c; 1024]);
    assert_eq!(s.borrow().reads, 0);
    assert!(c.into_inner().is_ok());
}

#[test]
fn large_streaming_read_bypasses_clean_cache_to_preserve_metadata() {
    use aluminos_block::IoClass;
    let state = Rc::new(RefCell::new(State {
        stable: vec![0; 512 * 2048],
        volatile: vec![0; 512 * 2048],
        max_transfer: 512,
        ..State::default()
    }));
    let device = Device { state: state.clone(), pending: VecDeque::new() };
    let mut c = Cache::with_limits(device, 256 * 1024, 256 * 1024).ok().unwrap();
    c.set_io_class(IoClass::Demand);
    read(&mut c, 0, 8);        // 4 KiB metadata -> cached
    read(&mut c, 512, 512);    // 256 KiB Demand streaming read -> bypasses Clean cache
    assert_eq!(state.borrow().reads, 2);
    read(&mut c, 0, 8);        // metadata must still be a Clean cache hit!
    assert_eq!(state.borrow().reads, 2);
    // Speculative readahead of > 128 KiB MUST populate Clean so the following Demand read hits!
    c.set_io_class(IoClass::Speculative);
    read(&mut c, 1024, 512);
    assert_eq!(state.borrow().reads, 3);
    c.set_io_class(IoClass::Demand);
    read(&mut c, 1024, 512);
    assert_eq!(state.borrow().reads, 3);
    assert!(c.into_inner().is_ok());
}

#[test]
fn speculative_streaming_reads_evict_data_before_hot_metadata() {
    use aluminos_block::IoClass;
    let state = Rc::new(RefCell::new(State {
        stable: vec![0; 512 * 4096],
        volatile: vec![0; 512 * 4096],
        max_transfer: 256,
        ..State::default()
    }));
    let device = Device { state: state.clone(), pending: VecDeque::new() };
    // 256 KiB clean cache -> metadata budget is 64 KiB (16 x 4 KiB blocks).
    let mut c = Cache::with_limits(device, 128 * 1024, 256 * 1024).ok().unwrap();
    c.set_io_class(IoClass::Demand);
    for blk in 0..8u64 {
        read(&mut c, blk * 8, 8); // 8 x 4 KiB metadata blocks = 32 KiB
    }
    let reads_after_meta = state.borrow().reads;
    assert_eq!(reads_after_meta, 8);

    // Stream 512 KiB (2x clean_limit) of 64 KiB speculative data reads.
    c.set_io_class(IoClass::Speculative);
    for chunk in 0..8u64 {
        read(&mut c, 512 + chunk * 128, 128);
    }
    let reads_after_stream = state.borrow().reads;
    assert_eq!(reads_after_stream, reads_after_meta + 8);

    // Every hot 4 KiB metadata block must still hit Clean with zero device reads.
    c.set_io_class(IoClass::Demand);
    for blk in 0..8u64 {
        read(&mut c, blk * 8, 8);
    }
    assert_eq!(state.borrow().reads, reads_after_stream);
    assert!(c.into_inner().is_ok());
}

#[test]
fn wait_dirty_read_resolves_from_write_allocate_without_zero_sector_io() {
    let state = Rc::new(RefCell::new(State {
        stable: vec![0x11; 64 * 512],
        volatile: vec![0x11; 64 * 512],
        max_transfer: 64,
        ..State::default()
    }));
    let device = Device { state: state.clone(), pending: VecDeque::new() };
    let mut c = Cache::with_limits(device, 64 * 1024, 64 * 1024).ok().unwrap();
    // Populate sectors 8..16 in Clean first.
    let initial = read(&mut c, 8, 8);
    assert_eq!(initial.as_slice(), &[0x11; 4096]);
    // Write sectors 0..8 (dirty, not covering 8..16) so a wider read 0..16
    // partially overlaps dirty and must wait_dirty.
    let wdata = vec![0x7a; 4096];
    c.try_write(0, &wdata).unwrap();
    let _ = c.poll().unwrap(); // accept pending write into dirty
    // Now queue read 0..16: partially overlaps dirty (0..8) and clean (8..16) -> wait_dirty = true.
    c.try_read(0, 16).unwrap();
    // Drive until read completes: dirty write 0..8 drains and write-allocates into Clean,
    // so 0..16 is now 100% covered in Clean and must complete without issuing a 0-sector read!
    let mut got = None;
    for _ in 0..64 {
        if let Some(Completion::Read { sector, data }) = c.poll().unwrap() {
            assert_eq!(sector, 0);
            got = Some(data);
            break;
        }
    }
    let got = got.expect("wait_dirty read should complete from write-allocated Clean cache");
    assert_eq!(&got[..4096], &[0x7a; 4096]);
    assert_eq!(&got[4096..], &[0x11; 4096]);
    // Only the initial read of sectors 8..16 hit the device; 0..16 resolved from Clean.
    assert_eq!(state.borrow().reads, 1);
    assert!(c.into_inner().is_ok());
}
