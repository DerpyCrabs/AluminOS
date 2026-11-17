use aluminos_nvme::channel::{self,Client,Server,Notify,Request};
use aluminos_block::{BlockDevice,Completion,Error,Geometry};
use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};
#[derive(Default)]struct Wake {requests:AtomicUsize,completions:AtomicUsize}
impl Notify for Wake {
    fn request(&self){self.requests.fetch_add(1,Ordering::Relaxed);}
    fn completion(&self){self.completions.fetch_add(1,Ordering::Relaxed);}
}
fn pair()->(Client,Server,Arc<Wake>) {
    let wake=Arc::new(Wake::default());let (c,s)=channel::pair(Geometry{sectors:1024,read_only:false},16,4,wake.clone()).unwrap();(c,s,wake)
}
#[test]
fn bounded_channels_copy_writes_and_return_out_of_order_receipts() {
    let (mut client,mut server,wake)=pair();
    for sector in 0..4 {let mut bytes=vec![sector as u8;512];client.try_write(sector,&bytes).unwrap();bytes.fill(0xff);}
    assert_eq!(client.try_read(8,1),Err(Error::Busy));assert_eq!(client.try_flush(),Err(Error::Busy));
    let mut work=Vec::new();while let Some(w)=server.take(){work.push(w);}
    assert_eq!(work.len(),4);
    for w in work.into_iter().rev() {
        let Request::Write{sector,data}=w.request else{panic!()};assert_eq!(data,vec![sector as u8;512]);
        server.finish(w.ticket,Ok(Completion::Write{sector,sectors:1})).unwrap();
        assert!(client.prepare_wait().unwrap());assert_eq!(client.poll().unwrap(),Some(Completion::Write{sector,sectors:1}));
    }
    assert_eq!(wake.requests.load(Ordering::Relaxed),4);assert_eq!(wake.completions.load(Ordering::Relaxed),4);
    client.try_flush().unwrap();assert_eq!(client.try_read(8,1),Err(Error::Busy));
    let w=server.take().unwrap();server.finish(w.ticket,Ok(Completion::Flush)).unwrap();
    assert_eq!(client.try_read(8,1),Err(Error::Busy));assert_eq!(client.poll().unwrap(),Some(Completion::Flush));
    client.try_read(8,1).unwrap();assert!(!client.prepare_wait().unwrap());
}
#[test]
fn bounds_readonly_and_overlaps_reject_before_owner_notification() {
    let (mut client,mut server,wake)=pair();
    for (sector,count) in [(0,0),(0,17),(1024,1),(u64::MAX,1)] {assert_eq!(client.try_read(sector,count),Err(Error::Bounds));}
    assert_eq!(client.try_write(0,&[0;513]),Err(Error::Bounds));assert!(!server.ready());assert_eq!(wake.requests.load(Ordering::Relaxed),0);
    client.try_read(2,8).unwrap();assert_eq!(client.try_write(9,&[0;512]),Err(Error::Busy));
    let w=server.take().unwrap();server.finish(w.ticket,Ok(Completion::Read{sector:2,data:vec![3;4096].into()})).unwrap();
    assert_eq!(client.try_read(2,1),Err(Error::Busy));client.poll().unwrap();client.try_read(2,1).unwrap();
    let (mut readonly,_)=channel::pair(Geometry{sectors:1,read_only:true},1,1,wake).unwrap();
    assert_eq!(readonly.try_write(0,&[0;512]),Err(Error::ReadOnly));
}
#[test]
fn wrong_channel_and_malformed_completion_cannot_release_another_request() {
    let (mut a,mut sa,_)=pair();let (mut b,mut sb,_)=pair();
    a.try_read(0,1).unwrap();b.try_read(8,1).unwrap();let wa=sa.take().unwrap();let wb=sb.take().unwrap();
    assert_eq!(sb.finish(wa.ticket,Ok(Completion::Read{sector:8,data:vec![0;512].into()})),Err(Error::Device));
    assert!(!b.prepare_wait().unwrap());
    sb.finish(wb.ticket,Ok(Completion::Read{sector:8,data:vec![0;511].into()})).unwrap();
    assert_eq!(b.poll(),Err(Error::Device));assert!(sb.is_closed());
    assert_eq!(b.try_read(10,1),Err(Error::Device));assert!(a.poll().unwrap().is_none());
}
#[test]
fn close_racing_taken_work_never_revives_clients_and_errors_remain_specific() {
    let (mut client,mut server,wake)=pair();client.try_flush().unwrap();let work=server.take().unwrap();drop(client);
    assert!(server.is_closed());assert_eq!(server.finish(work.ticket,Ok(Completion::Flush)),Err(Error::Device));
    assert!(wake.requests.load(Ordering::Relaxed)>=2);
    let (mut client,mut server,_)=pair();client.try_read(0,1).unwrap();let work=server.take().unwrap();
    server.finish(work.ticket,Err(Error::Timeout)).unwrap();drop(server);assert_eq!(client.poll(),Err(Error::Timeout));
    let (mut client,server,_)=pair();client.try_read(0,1).unwrap();drop(server);assert_eq!(client.poll(),Err(Error::Device));
}
#[test]
fn channels_cross_threads_without_transferring_hardware_authority() {
    let (mut client,mut server,_)=pair();
    let owner=std::thread::spawn(move ||{
        for _ in 0..1000 {
            let work=loop{if let Some(w)=server.take(){break w;}std::thread::yield_now();};
            let Request::Write{sector,data}=work.request else{panic!()};assert_eq!(data,vec![(sector%251) as u8;512]);
            server.finish(work.ticket,Ok(Completion::Write{sector,sectors:1})).unwrap();
        }
        while !server.is_closed(){std::thread::yield_now();}
    });
    for sector in 0..1000 {
        client.try_write(sector,&vec![(sector%251) as u8;512]).unwrap();
        loop {if let Some(c)=client.poll().unwrap(){assert_eq!(c,Completion::Write{sector,sectors:1});break;}std::thread::yield_now();}
    }
    drop(client);owner.join().unwrap();
}
