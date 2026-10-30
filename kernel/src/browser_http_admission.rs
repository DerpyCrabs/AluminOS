//! Both fixed and DNS routes enter the same finite HTTP admission queue.
extern crate alloc;
use alloc::vec::Vec;
use aluminos_http::{client::{Manager,Request,Limits,RequestId,Error},worker::Destination};
pub(crate) fn start(manager:&mut Manager,destination:Destination,request:Request,roots:Vec<Vec<u8>>,
    time:&'static dyn aluminos_tls::TimeSource,entropy:&'static aluminos_tls::Runtime,limits:Limits,now:u64)->Result<RequestId,Error> {
    match destination {
        Destination::Resolved(route)=>manager.start_queued(route,request,roots,time,entropy,limits,now),
        Destination::Resolve{server_name,authority,port,dns_server}=>manager.start_queued_resolving(server_name,authority,port,dns_server,request,roots,time,entropy,limits,now),
    }
}
