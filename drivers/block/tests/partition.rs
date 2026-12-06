use aluminos_block::{partition::Partition,BlockDevice,Completion,Error,Geometry};
use std::{cell::RefCell,rc::Rc,collections::VecDeque};
#[derive(Default)]
struct State {requests:Vec<(u64,u32)>,done:VecDeque<Completion>,reject:bool,readonly:bool}
struct Device(Rc<RefCell<State>>);
impl BlockDevice for Device {
    fn geometry(&self)->Geometry{Geometry{sectors:100,read_only:self.0.borrow().readonly}}
    fn queue_depth(&self)->usize{4}
    fn max_transfer_sectors(&self)->u32{8}
    fn supports_flush(&self)->bool{true}
    fn try_read(&mut self,s:u64,n:u32)->Result<(),Error>{
        let mut state=self.0.borrow_mut();if state.reject{return Err(Error::Busy)}
        state.requests.push((s,n));state.done.push_front(Completion::Read{sector:s,data:vec![s as u8;n as usize*512].into()});Ok(())
    }
    fn try_write(&mut self,s:u64,data:&[u8])->Result<(),Error>{
        let mut state=self.0.borrow_mut();if state.reject{return Err(Error::Busy)}
        let n=(data.len()/512) as u32;state.requests.push((s,n));state.done.push_front(Completion::Write{sector:s,sectors:n});Ok(())
    }
    fn try_flush(&mut self)->Result<(),Error>{self.0.borrow_mut().done.push_front(Completion::Flush);Ok(())}
    fn poll(&mut self)->Result<Option<Completion>,Error>{Ok(self.0.borrow_mut().done.pop_front())}
}
fn setup()->(Partition<Device>,Rc<RefCell<State>>){
    let state=Rc::new(RefCell::new(State::default()));
    (Partition::new(Device(state.clone()),20,16).ok().unwrap(),state)
}
#[test]
fn rejects_invalid_extents_and_requests_before_transport(){
    for (start,len) in [(0,0),(99,2),(u64::MAX,2),(1,u64::MAX)] {
        assert!(Partition::new(Device(Rc::new(RefCell::new(State::default()))),start,len).is_err());
    }
    let (mut p,s)=setup();
    for (sector,count) in [(16,1),(15,2),(0,0),(0,9),(u64::MAX,1)]{assert_eq!(p.try_read(sector,count),Err(Error::Bounds));}
    assert_eq!(p.try_write(15,&[0;1024]),Err(Error::Bounds));
    assert_eq!(p.try_write(0,&[0;513]),Err(Error::Bounds));
    s.borrow_mut().readonly=true;assert_eq!(p.try_write(0,&[0;512]),Err(Error::ReadOnly));
    assert!(s.borrow().requests.is_empty());
}
#[test]
fn preserves_parallel_out_of_order_io_and_flush_boundary(){
    let (mut p,s)=setup();assert_eq!(p.geometry().sectors,16);assert_eq!(p.queue_depth(),4);
    p.try_read(0,2).unwrap();p.try_write(15,&[3;512]).unwrap();
    assert_eq!(p.try_write(1,&[0;512]),Err(Error::Busy));assert_eq!(p.try_flush(),Err(Error::Busy));
    assert_eq!(p.poll(),Ok(Some(Completion::Write{sector:15,sectors:1})));
    assert_eq!(p.poll(),Ok(Some(Completion::Read{sector:0,data:vec![20;1024].into()})));
    assert_eq!(s.borrow().requests,[(20,2),(35,1)]);
    p.try_flush().unwrap();
    // Writes remain serialized behind an in-flight flush, while independent reads run concurrently.
    assert_eq!(p.try_write(0,&[0;512]),Err(Error::Busy));
    assert_eq!(p.try_flush(),Err(Error::Busy));
    p.try_read(0,1).unwrap();
    assert_eq!(p.poll(),Ok(Some(Completion::Read{sector:0,data:vec![20;512].into()})));
    assert_eq!(p.poll(),Ok(Some(Completion::Flush)));assert!(p.into_inner().is_ok());
}
#[test]
fn allows_flush_while_reads_are_in_flight_without_blocking_readers(){
    let (mut p,_s)=setup();
    p.try_read(0,2).unwrap();
    p.try_flush().unwrap();
    assert_eq!(p.try_write(4,&[1;512]),Err(Error::Busy));
    p.try_read(4,1).unwrap();
    assert_eq!(p.poll(),Ok(Some(Completion::Read{sector:4,data:vec![24;512].into()})));
    assert_eq!(p.poll(),Ok(Some(Completion::Flush)));
    assert_eq!(p.poll(),Ok(Some(Completion::Read{sector:0,data:vec![20;1024].into()})));
    assert!(p.into_inner().is_ok());
}
#[test]
fn rejected_submission_does_not_consume_slots(){
    let (mut p,s)=setup();s.borrow_mut().reject=true;
    for _ in 0..8{assert_eq!(p.try_read(0,1),Err(Error::Busy));}
    s.borrow_mut().reject=false;
    for sector in 0..4{p.try_read(sector,1).unwrap();}
    assert_eq!(p.try_read(4,1),Err(Error::Busy));
    for sector in (0..4).rev(){assert_eq!(p.poll(),Ok(Some(Completion::Read{sector,data:vec![20+sector as u8;512].into()})));}
    assert!(p.into_inner().is_ok());
}
#[test]
fn malformed_or_unrequested_completion_quarantines_the_transport(){
    for bad in [Completion::Read{sector:20,data:vec![0;511].into()},Completion::Read{sector:19,data:vec![0;512].into()},Completion::Write{sector:20,sectors:1},Completion::Flush]{
        let (mut p,s)=setup();p.try_read(0,1).unwrap();
        s.borrow_mut().done.clear();s.borrow_mut().done.push_back(bad);
        assert_eq!(p.poll(),Err(Error::Device));assert_eq!(p.try_read(1,1),Err(Error::Device));
        assert!(p.into_inner().is_err());
    }
}
