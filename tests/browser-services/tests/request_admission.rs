//! Exercise production admission with a transport that records accepted requests.
extern crate alloc;
use aluminos_browser_services::{Bytes, IdMap};
use aluminos_http::{client::{Error, Route}, worker::Destination};

struct BrowserOwner;
impl BrowserOwner {
    fn die(&self) -> ! { panic!("unexpected admission failure") }
}
mod browser_guest {
    pub fn native_failure(_: core::fmt::Arguments) {}
}
mod browser_http {
    pub fn active_dns_server() -> [u8; 4] { [10, 0, 2, 3] }
}
#[path="../../../kernel/src/browser_route.rs"]mod browser_route;
#[derive(Clone,Copy,PartialEq,Eq)]struct NativeId(u64);
impl NativeId{fn get(self)->u64{self.0}}
struct Manager(usize);impl Manager{fn active(&self)->usize{self.0}}
struct AdmissionState{stopped:bool,mapping:IdMap<NativeId>,route:Route,roots:Vec<Vec<u8>>,public_roots:Vec<Vec<u8>>,manager:Manager}
impl AdmissionState{
    fn begin(&mut self,_destination:Destination,_request:aluminos_http::client::Request,_roots:Vec<Vec<u8>>,_now:u64,streamed:bool,policy:bool)->Result<NativeId,Error>{assert!(!streamed);assert!(!policy);self.manager.0+=1;Ok(NativeId(self.manager.0 as u64))}
}
fn error(_: &Error)->u32{8}
include!(concat!(env!("OUT_DIR"),"/production_admission.rs"));
fn state()->AdmissionState {
    AdmissionState{stopped:false,mapping:IdMap::default(),route:Route{server_name:"aluminos.test".into(),authority:b"aluminos.test".to_vec(),endpoint:aluminos_network::Endpoint{address:[10,0,2,2],port:8443}},roots:vec![],public_roots:vec![],manager:Manager(0)}
}
fn start(state:&mut AdmissionState,id:u64,url:&[u8])->u32{
    let request=aluminos_browser_services::Request{id,method:Bytes::from_slice(b"GET"),url:Bytes::from_slice(url),body:Bytes::from_slice(b""),headers:core::ptr::null(),header_count:0,cache_mode:0};
    // SAFETY: all descriptor bytes live through this synchronous copying call.
    unsafe{state.start(&BrowserOwner,&request,0)}
}
#[test]
fn media_requests_use_transport_and_share_its_request_id_namespace() {
    let mut state = state();
    let media = b"https://derp.in-os.aluminos.test/api/files/search?q=notes";
    assert_eq!(start(&mut state, 1, media), 0);
    assert_eq!(state.mapping.native(1).unwrap().get(), 1);
    assert_eq!(start(&mut state, 1, b"https://outside.test/"), 7);
    assert_eq!(state.manager.active(), 1);
    assert_eq!(start(&mut state, 2, b"https://outside.test/"), 0);
    assert_eq!(state.manager.active(), 2);
}
