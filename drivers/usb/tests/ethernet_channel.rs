use std::sync::{Arc,atomic::{AtomicUsize,Ordering},mpsc};
use aluminos_usb::ethernet::channel::{self,Notify,RX_CAPACITY};
use aluminos_net::{Error,Frame,FrameRef,FrameSink,MacAddress,NetworkDevice};
#[derive(Default)]struct Signals{requests:AtomicUsize,completions:AtomicUsize}
impl Notify for Signals{fn request(&self){self.requests.fetch_add(1,Ordering::SeqCst);}fn completion(&self){self.completions.fetch_add(1,Ordering::SeqCst);}}
struct Sink{limit:usize,frames:Vec<Frame>}
impl Sink{fn new(limit:usize)->Self{Self{limit,frames:vec![]}}}
impl FrameSink for Sink{fn can_receive(&self)->bool{self.frames.len()<self.limit}fn receive(&mut self,f:FrameRef<'_>){assert!(self.can_receive());self.frames.push(Frame::copy_from(f));}}
const MAC:MacAddress=MacAddress([0x52,0x54,0,1,2,3]);
#[test]fn tx_is_owned_and_busy_until_completion_reclaimed_even_with_full_rx_sink(){
    let signals=Arc::new(Signals::default());let (mut owner,mut client)=channel::pair(MAC,signals.clone());assert_eq!(client.mac_address(),MAC);
    let mut bytes=[7;64];client.transmit(FrameRef::new(&bytes).unwrap()).unwrap();bytes.fill(0);
    assert!(owner.has_request());let frame=owner.take_transmit().unwrap();assert_eq!(frame.as_ref().bytes(),[7;64]);assert!(owner.take_transmit().is_none());assert!(!owner.has_request());
    assert_eq!(client.transmit(FrameRef::new(&bytes).unwrap()),Err(Error::Busy));assert_eq!(client.prepare_wait(),Ok(false));
    owner.transmitted().unwrap();assert_eq!(owner.transmitted(),Err(Error::Protocol));assert_eq!(client.prepare_wait(),Ok(true));
    assert_eq!(client.transmit(FrameRef::new(&bytes).unwrap()),Err(Error::Busy));
    let mut sink=Sink::new(0);assert_eq!(client.poll(0,&mut sink),Ok(0));assert_eq!(client.prepare_wait(),Ok(true));assert_eq!(client.poll(1,&mut sink),Ok(1));assert_eq!(client.prepare_wait(),Ok(false));
    client.transmit(FrameRef::new(&bytes).unwrap()).unwrap();assert_eq!(signals.requests.load(Ordering::SeqCst),2);assert_eq!(signals.completions.load(Ordering::SeqCst),1);
}
#[test]fn receive_capacity_budget_and_wakes_preserve_frame_order(){
    let signals=Arc::new(Signals::default());let (mut owner,mut client)=channel::pair(MAC,signals.clone());
    for n in 0..RX_CAPACITY{assert!(owner.can_receive());owner.receive(FrameRef::new(&[n as u8;64]).unwrap());}assert!(!owner.can_receive());assert_eq!(signals.completions.load(Ordering::SeqCst),RX_CAPACITY);
    let mut sink=Sink::new(0);assert_eq!(client.poll(100,&mut sink),Ok(0));assert!(!owner.can_receive());
    sink.limit=100;assert_eq!(client.poll(3,&mut sink),Ok(3));assert!(owner.can_receive());assert_eq!(signals.requests.load(Ordering::SeqCst),3);
    assert_eq!(client.poll(100,&mut sink),Ok(RX_CAPACITY-3));assert_eq!(client.prepare_wait(),Ok(false));assert_eq!(signals.requests.load(Ordering::SeqCst),RX_CAPACITY);
    for (n,frame) in sink.frames.iter().enumerate(){assert_eq!(frame.as_ref().bytes(),[n as u8;64]);}
}
#[test]fn combined_completion_budget_counts_tx_and_rx_once(){
    let (mut owner,mut client)=channel::pair(MAC,Arc::new(Signals::default()));let f=FrameRef::new(&[1;64]).unwrap();
    client.transmit(f).unwrap();owner.take_transmit().unwrap();owner.transmitted().unwrap();owner.receive(f);
    let mut sink=Sink::new(100);assert_eq!(client.poll(1,&mut sink),Ok(1));assert!(sink.frames.is_empty());assert_eq!(client.poll(1,&mut sink),Ok(1));assert_eq!(sink.frames.len(),1);assert_eq!(client.poll(100,&mut sink),Ok(0));
}
#[test]fn close_or_drop_revokes_all_pending_states_and_wakes_both_sides_once(){
    for phase in 0..4{let signals=Arc::new(Signals::default());let (mut owner,mut client)=channel::pair(MAC,signals.clone());let f=FrameRef::new(&[1;64]).unwrap();
        if phase>0{client.transmit(f).unwrap();}if phase>1{owner.take_transmit().unwrap();}if phase>2{owner.transmitted().unwrap();}owner.receive(f);
        let before=(signals.requests.load(Ordering::SeqCst),signals.completions.load(Ordering::SeqCst));owner.close();owner.close();
        assert!(owner.closed());assert!(!owner.can_receive());assert!(owner.take_transmit().is_none());assert_eq!(owner.transmitted(),Err(Error::Device));assert_eq!(client.prepare_wait(),Err(Error::Device));assert_eq!(client.transmit(f),Err(Error::Device));assert_eq!(client.poll(1,&mut Sink::new(100)),Err(Error::Device));
        drop(client);drop(owner);assert_eq!(signals.requests.load(Ordering::SeqCst),before.0+1);assert_eq!(signals.completions.load(Ordering::SeqCst),before.1+1);
    }
    let (owner,client)=channel::pair(MAC,Arc::new(Signals::default()));drop(client);assert!(owner.closed());assert!(owner.has_request());
    let (owner,client)=channel::pair(MAC,Arc::new(Signals::default()));drop(owner);assert_eq!(client.prepare_wait(),Err(Error::Device));
}
#[test]fn independent_clients_and_worker_exchange_only_owned_frames(){
    struct Events{request:mpsc::Sender<()>,completion:mpsc::Sender<()>}
    impl Notify for Events{fn request(&self){let _=self.request.send(());}fn completion(&self){let _=self.completion.send(());}}
    let (request,requests)=mpsc::channel();let (completion,completions)=mpsc::channel();
    let (mut owner,mut client)=channel::pair(MAC,Arc::new(Events{request,completion}));
    let (finish,finished)=mpsc::channel();let worker=std::thread::spawn(move||{
        requests.recv_timeout(std::time::Duration::from_secs(5)).unwrap();let frame=owner.take_transmit().unwrap();assert_eq!(frame.as_ref().bytes(),[9;1514]);
        owner.transmitted().unwrap();owner.receive(frame.as_ref());finished.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    });
    client.transmit(FrameRef::new(&[9;1514]).unwrap()).unwrap();let mut sink=Sink::new(1);let mut count=0;
    while count<2{completions.recv_timeout(std::time::Duration::from_secs(5)).unwrap();count+=client.poll(2,&mut sink).unwrap();}
    assert_eq!(sink.frames[0].as_ref().bytes(),[9;1514]);finish.send(()).unwrap();worker.join().unwrap();assert_eq!(client.prepare_wait(),Err(Error::Device));
    let (_owner,fresh)=channel::pair(MAC,Arc::new(Signals::default()));assert_eq!(fresh.prepare_wait(),Ok(false));
}
#[test]fn pipelined_channel_batches_tx_rx_and_coalesces_wakes(){
    let signals=Arc::new(Signals::default());
    let (mut owner,mut client)=channel::pair_pipelined(MAC,signals.clone(),64,32);
    for i in 0..32u8 {
        let bytes=[i;64];
        client.transmit_more(FrameRef::new(&bytes).unwrap(), i < 31).unwrap();
    }
    assert_eq!(client.transmit(FrameRef::new(&[99;64]).unwrap()), Err(Error::Busy));
    assert_eq!(signals.requests.load(Ordering::SeqCst), 1);
    for i in 0..32u8 {
        let frame=owner.take_transmit().unwrap();
        assert_eq!(frame.as_ref().bytes(), [i;64]);
    }
    assert!(owner.take_transmit().is_none());
    owner.transmitted_n(32).unwrap();
    assert_eq!(signals.completions.load(Ordering::SeqCst), 1);
    // Pipelined TX credits are available immediately once transmitted_n retires inflight frames.
    client.transmit(FrameRef::new(&[77;64]).unwrap()).unwrap();
    assert_eq!(owner.take_transmit().unwrap().as_ref().bytes(), [77;64]);
    owner.transmitted().unwrap();
    for i in 0..64u8 {
        assert!(owner.receive_coalesced(FrameRef::new(&[i;64]).unwrap()));
    }
    assert!(!owner.can_receive());
    owner.flush_rx();
    let mut sink=Sink::new(128);
    let polled=client.poll(128,&mut sink).unwrap();
    assert!(polled >= 64);
    assert_eq!(sink.frames.len(), 64);
    for (i, frame) in sink.frames.iter().enumerate() {
        assert_eq!(frame.as_ref().bytes(), [i as u8; 64]);
    }
}
