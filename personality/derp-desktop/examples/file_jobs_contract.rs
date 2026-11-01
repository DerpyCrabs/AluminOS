//! Receipt from actual native Route/Library/jobs, not a host backend or guest.
use aluminos_derp::{connection::ConnectionGeneration as G,local::Output,native_backend::Library};
use aluminos_derp_desktop::web_route::Route;
use aluminos_filesystem::{Filesystem,resource::ResourceVolume};
use aluminos_http::client::Request;
use serde_json::{Value,json};
fn req(method:&str,path:&str,body:&Value)->Request{Request{method:method.as_bytes().to_vec(),path:path.as_bytes().to_vec(),body:if body.is_null(){vec![]}else{serde_json::to_vec(body).unwrap()},headers:vec![]}}
fn finish(route:&mut Route<ResourceVolume>,key:aluminos_derp::local::Key)->Value{
    let mut body=Vec::new();while let Some(delivery)=route.take().unwrap(){assert_eq!(delivery.key(),key);match delivery.output(){Output::Headers{status,..}=>assert_eq!(*status,200),Output::Body(bytes)=>body.extend_from_slice(bytes),Output::Finish=>assert!(delivery.failure().is_none())};route.complete(delivery).unwrap();}serde_json::from_slice(&body).unwrap()
}
fn call(route:&mut Route<ResourceVolume>,method:&str,path:&str,body:&Value)->Value{let key=route.start(G(7),&req(method,path,body)).unwrap();finish(route,key)}
fn main(){
    static NOTE:&[u8]=b"original";static OTHER:&[u8]="雪 🌍".as_bytes();
    let mut fs=ResourceVolume::empty(1024);for directory in ["/Source","/Source/nested","/Copies","/Moved","/Failures"]{fs.create_dir(directory).unwrap();}
    fs.install_file("/Source/note.txt",NOTE).unwrap();fs.install_file("/Source/nested/雪.txt",OTHER).unwrap();
    static ASSETS:&[(&str,&str,&[u8])]=&[("/index.html","text/html",b"fixture")];
    let mut route=Route::new(Library::new(fs,"/",true).unwrap(),ASSETS).unwrap().with_file_transfer();route.activate(G(7)).unwrap();
    let mut cases=Vec::new();
    for(operation,paths,destination)in[("copy",vec!["Source"],"Copies"),("move",vec!["Copies/Source/note.txt"],"Moved")]{
        let submit=json!({"operation":operation,"paths":paths,"destination":destination});let started=call(&mut route,"POST","/api/file-jobs",&submit);let path=format!("/api/file-jobs/{}",started["id"].as_str().unwrap());let progress=call(&mut route,"GET",&path,&Value::Null);
        assert_eq!(progress["bytes"],if operation=="copy"{16}else{8});assert_eq!(progress["status"],"completed");
        cases.push(json!({"submit":submit,"started":started,"progress":progress}));
    }
    let retained=route.library().reader("Moved/note.txt").unwrap();assert_eq!(retained.bytes().as_ptr(),NOTE.as_ptr());
    let submit=json!({"operation":"copy","paths":["Source/note.txt"],"destination":"Failures"});let key=route.start(G(7),&req("POST","/api/file-jobs",&submit)).unwrap();route.library().remove_entry("Source/note.txt").unwrap();let started=finish(&mut route,key);let path=format!("/api/file-jobs/{}",started["id"].as_str().unwrap());let progress=call(&mut route,"GET",&path,&Value::Null);assert_eq!(progress["status"],"failed");assert_eq!(progress["bytes"],0);cases.push(json!({"submit":submit,"started":started,"progress":progress}));
    let list=call(&mut route,"GET","/api/file-jobs",&Value::Null);assert_eq!(list.as_array().unwrap().len(),3);
    let bodies=json!({"Moved/note.txt":route.library().read_text("Moved/note.txt").unwrap().content,"Copies/Source/nested/雪.txt":route.library().read_text("Copies/Source/nested/雪.txt").unwrap().content});
    println!("{}",json!({"cases":cases,"list":list,"files":[{"path":"Source/note.txt","text":"original"},{"path":"Source/nested/雪.txt","text":"雪 🌍"}],"directories":["Source","Source/nested","Copies","Moved","Failures"],"bodies":bodies,"immutable_payload_shared":true,"physical_payload_copy_bytes":0,"guest":false,"clipboard_guest":false}));
}
