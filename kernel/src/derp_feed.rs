//! Owner-local app feed adapter. Observer callbacks only update scalar ownership.
use super::*;
use aluminos_derp::feed::{Broker,Producer,StopToken,Delivery,Message,requests::Requests};
use aluminos_derp_desktop::feed::{Command,Reply};

pub(super) struct State {
    broker:RefCell<Broker>,requests:RefCell<Requests>,drains:RefCell<Vec<Drain>>,pump:Cell<bool>,pending:RefCell<Option<PendingDelivery>>,
}
struct PendingDelivery {
    sequence: u32,
    delivery: Delivery,
    submitted: bool,
}
// The WebContent thread only publishes a scalar result. Registry and lease
// transitions stay on the desktop owner. Zero means no completion is pending.
static RECEIPT: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static NEXT_SEQUENCE: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(1);
extern "C" fn completed(sequence: u64, status: u32) {
    use core::sync::atomic::Ordering;
    let pending = sequence << 32 | u64::from(u32::MAX);
    let result = sequence << 32 | u64::from(status);
    let _ = RECEIPT.compare_exchange(pending, result, Ordering::Release, Ordering::Relaxed);
}

struct Drain {token:StopToken,queued:bool,cancelled:bool}
impl State {pub(super) fn new()->Self {Self{broker:RefCell::new(Broker::memory_backed()),requests:RefCell::new(Requests::default()),drains:RefCell::new(Vec::new()),pump:Cell::new(false),pending:RefCell::new(None)}}}
fn feed()-> &'static State {&state().feed}
pub(super) fn command(view:ViewId,command:Command)->Result<Reply,Error>{
    let f=feed();
    for view in f.requests.borrow().poisoned_views(){f.broker.borrow_mut().quarantine(view);}
    let accepted=match command {
        Command::Subscribe(existing)=>{
            let subscription=f.broker.borrow_mut().subscribe(view,existing)?;
            if let Err(error)=f.requests.borrow_mut().register(view,subscription.channel) {
                f.broker.borrow_mut().quarantine(view);
                return Err(error);
            }
            crate::browser_guest::native_failure(format_args!("derp-feed subscribe view={} channel={} subscription={}",view.0,subscription.channel.0,subscription.id.0));
            return Ok(Reply::Subscription(subscription));
        }
        Command::Unsubscribe(subscription)=>f.broker.borrow_mut().unsubscribe(view,subscription)?,
        Command::Online(channel,online)=>f.broker.borrow_mut().set_online(view,channel,online)?,
        Command::Resync(channel,lease)=>f.broker.borrow_mut().request_resync(view,channel,lease),
        Command::Disconnected(channel,lease)=>{
            let accepted=f.broker.borrow_mut().disconnected(view,channel,lease);
            if accepted{let generation=state().connection.borrow().generation();state().connection.borrow_mut().disconnected(generation);}
            accepted
        },
        Command::Publish(channel,lease,event)=>{
            let connected=event.kind()=="connected";
            let accepted=f.broker.borrow_mut().publish(view,channel,lease,event)?;
            if accepted&&connected{let generation=state().connection.borrow().generation();state().connection.borrow_mut().connected(generation);}
            accepted
        },
        Command::Drain(channel,lease)=>{
            let token=f.broker.borrow().current_stop(view,channel,lease);
            if let Some(token)=token {
                let mut drains=f.drains.borrow_mut();
                if !drains.iter().any(|d|d.token==token){
                    drains.try_reserve(1).map_err(|_|Error::Capacity)?;
                    drains.push(Drain{token,queued:false,cancelled:false});
                }
                true
            }else{false}
        }
    };Ok(Reply::Accepted(accepted))
}
/// Called only after the real close flush has admitted its native Stop task.
pub(super) fn begin_view_stop(view:ViewId){feed().broker.borrow_mut().begin_view_stop(view);}
pub(super) fn retire_view(view:ViewId){
    let f=feed();f.requests.borrow_mut().retire_view(view,true).unwrap_or_else(|_|owner().die());
    if let Err(error)=f.broker.borrow_mut().retire_view(view,true){crate::browser_guest::native_failure(format_args!("derp-feed retirement {error:?}"));}
    f.drains.borrow_mut().retain(|d|d.token.producer().view!=view);
}
/// No Registry lookup: completion remains valid while a view is retiring.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_derp_v1_feed_request_started(view:u64,request:u64){
    owner().assert_owner();let _mask=owner().irq_mask();
    feed().requests.borrow_mut().started(ViewId(view),request);
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_derp_v1_feed_request_finished(view:u64,request:u64){
    owner().assert_owner();let _mask=owner().irq_mask();
    feed().requests.borrow_mut().finished(ViewId(view),request);
}
unsafe extern "C" {
    fn aluminos_derp_v1_feed_deliver(view:u64,channel:u64,epoch:u64,kind:u32,event:aluminos_derp_desktop::feed::EventInput, completed:extern "C" fn(u64,u32), sequence:u64)->u32;
    fn aluminos_derp_v1_feed_cancel(request:u64);
}
fn empty()->aluminos_derp_desktop::Bytes {aluminos_derp_desktop::Bytes{data:ptr::null(),size:0}}
fn bytes(text:&str)->aluminos_derp_desktop::Bytes {aluminos_derp_desktop::Bytes{data:text.as_ptr(),size:text.len()}}
fn input(delivery:&Delivery)->aluminos_derp_desktop::feed::EventInput {
    let mut input=aluminos_derp_desktop::feed::EventInput{kind:empty(),path:empty(),old_path:empty(),new_path:empty(),present:0};
    if let Message::Data{event,..}=delivery.message(){
        input.kind=bytes(event.kind());
        for (i,value) in [event.path(),event.old_path(),event.new_path()].into_iter().enumerate(){if let Some(value)=value {
            input.present|=1<<i;match i {0=>input.path=bytes(value),1=>input.old_path=bytes(value),_=>input.new_path=bytes(value)}
        }}
    }input
}
fn finish_delivery() {
    use core::sync::atomic::Ordering;
    let _mask = owner().irq_mask();
    let f = feed();
    let mut slot = f.pending.borrow_mut();
    let Some(pending) = slot.as_ref() else { return };
    let receipt = RECEIPT.load(Ordering::Acquire);
    if receipt >> 32 != u64::from(pending.sequence) || receipt as u32 == u32::MAX { return; }
    let status = receipt as u32;
    if status != 0 && f.broker.borrow().is_current(&pending.delivery) {
        let view = pending.delivery.view();
        let producer = f.broker.borrow().producer();
        f.broker.borrow_mut().quarantine(view);
        if let Some(p) = producer { f.broker.borrow_mut().quarantine(p.view); }
        crate::browser_guest::native_failure(format_args!("derp-feed delivery view={} status={status} quarantined",view.0));
    }
    slot.take();
}

pub(super) fn pump() {
    use core::sync::atomic::Ordering;
    let f = feed();
    let pending = {
        let _mask = owner().irq_mask();
        let retry = f.pending.borrow_mut().take();
        retry.or_else(|| {
            let delivery = f.broker.borrow_mut().take_delivery()?;
            if let Message::Start(lease) = delivery.message() {
                let producer = Producer { view: delivery.view(), channel: delivery.channel(), lease: *lease };
                if f.requests.borrow_mut().expect(producer).is_err() {
                    f.broker.borrow_mut().quarantine(delivery.view());
                    return None;
                }
            }
            let sequence = NEXT_SEQUENCE.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
                .unwrap_or_else(|_| owner().die());
            Some(PendingDelivery { sequence, delivery, submitted: false })
        })
    };
    if let Some(mut pending) = pending {
        let d = &pending.delivery;
        let current = { let _mask = owner().irq_mask(); f.broker.borrow().is_current(d) };
        if current {
            let (epoch, kind) = match d.message() {
                Message::Start(lease) => (lease.0, 0),
                Message::Stop(stop) => (stop.producer().lease.0, 1),
                Message::Data { subscription, .. } => (subscription.0, 2),
            };
            let sequence = u64::from(pending.sequence);
            RECEIPT.store(sequence << 32 | u64::from(u32::MAX), Ordering::Release);
            // The embedding copies borrowed event strings before returning.
            let status = unsafe { aluminos_derp_v1_feed_deliver(d.view().0,d.channel().0,epoch,kind,input(d),completed,sequence) };
            if status == 0 {
                crate::browser_guest::native_failure(format_args!(
                    "derp-feed delivery view={} channel={} epoch={} kind={kind}", d.view().0, d.channel().0, epoch));
            }
            pending.submitted = status != 12; // ALUMINOS_INTERACTION_BUSY is pre-admission.

            if pending.submitted && status != 0 { completed(sequence, status); }
            let _mask = owner().irq_mask();
            *f.pending.borrow_mut() = Some(pending);
        }
    }
    finish_delivery();
    let _mask = owner().irq_mask();
    f.pump.set(false);
}
pub(super) fn drain(token:StopToken){
    let ids={let _mask=owner().irq_mask();let f=feed();
        if f.broker.borrow().current_stop(token.producer().view,token.producer().channel,token.producer().lease)!=Some(token){return;}
        if token.start_dispatched(){f.requests.borrow().snapshot(token.producer())}else{Ok(Vec::new())}
    };
    if let Ok(ids)=ids {
        for id in &ids {
            let owns={let _mask=owner().irq_mask();feed().requests.borrow().owns(token.producer(),*id)};
            if owns {
                // SAFETY: revalidated owner-local exact request ID; cancellation
                // and response finish may reenter observers outside all borrows.
                unsafe{aluminos_derp_v1_feed_cancel(*id)};
            }
        }
        let _mask=owner().irq_mask();drop(ids);
        if let Some(d)=feed().drains.borrow_mut().iter_mut().find(|d|d.token==token){d.cancelled=true;d.queued=false;}
    }else{
        // Quarantine is deliberately sticky. No empty partial observer set can
        // authorize handoff; a full stopped-view retirement is required.
        let _mask=owner().irq_mask();feed().broker.borrow_mut().quarantine(token.producer().view);
    }
}
pub(super) fn fence(token:StopToken){
    let _mask=owner().irq_mask();let f=feed();let p=token.producer();
    let current=f.broker.borrow().current_stop(p.view,p.channel,p.lease)==Some(token);
    if current&&f.requests.borrow_mut().finish_drain(p,token.start_dispatched(),true){
        let result=f.broker.borrow_mut().finish_stop(token,true);
        crate::browser_guest::native_failure(format_args!("derp-feed drained view={} lease={} result={result:?}",p.view.0,p.lease.0));
        f.drains.borrow_mut().retain(|d|d.token!=token);
    }else if let Some(d)=f.drains.borrow_mut().iter_mut().find(|d|d.token==token){d.queued=false;}
}
pub(super) fn poll(){
    finish_delivery();
    let drain={let _mask=owner().irq_mask();let f=feed();
        for view in f.requests.borrow().poisoned_views(){f.broker.borrow_mut().quarantine(view);}
        f.drains.borrow().iter().find(|d|!d.queued).map(|d|(d.token,d.cancelled))
    };
    if let Some((token,cancelled))=drain {
        let job=if cancelled {Job::FeedFence(token)}else{Job::FeedDrain(token)};
        if enqueue(job).is_ok(){let _mask=owner().irq_mask();if let Some(d)=feed().drains.borrow_mut().iter_mut().find(|d|d.token==token){d.queued=true;}}
    }
    let ready={let _mask=owner().irq_mask();!feed().pump.get() && match feed().pending.borrow().as_ref() {
        Some(pending) => !pending.submitted,
        None => feed().broker.borrow().has_delivery(),
    }};
    if ready&&enqueue(Job::FeedPump).is_ok(){let _mask=owner().irq_mask();feed().pump.set(true);}
}

#[cfg(test)] pub(super) fn test_producer()->Option<Producer>{feed().broker.borrow().producer()}

/// Called only after all prior-generation app producers have natively retired.
pub(super) fn reset_after_retirement(){
    let f=feed();*f.broker.borrow_mut()=Broker::memory_backed();*f.requests.borrow_mut()=Requests::default();f.drains.borrow_mut().clear();f.pending.borrow_mut().take();f.pump.set(false);
}
