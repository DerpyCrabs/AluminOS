//! Copied app creation/removal wire boundary. Native operations stay typed;
//! every success response is fully owned before the exclusive storage mutation.
use aluminos_derp::{local::Reply,native_backend::{Library,BackendError}};
use aluminos_filesystem::{AtomicReplace,NodeKind};
use aluminos_http::client::Request;
use crate::{web,web_json::{Error,Object,Output,Scalar},web_route::Create};
type Result<T>=core::result::Result<T,Error>;
fn failure(error:BackendError)->Result<Reply>{match error{
    BackendError::Capacity=>Err(Error::Capacity),BackendError::Conflict=>web::failure(409,"Destination already exists"),BackendError::Storage(aluminos_filesystem::Error::DirectoryNotEmpty)=>web::failure(501,"Recursive native directory deletion is not installed"),other=>web::backend(other),
}}
fn success(message:&str)->Result<Reply>{let mut body=Output::new();body.bytes(b"{\"success\":true,\"message\":")?;body.quote(message)?;body.bytes(b"}")?;web::json(body)}
pub(crate) fn dispatch<F:AtomicReplace>(library:&mut Library<F>,create:Create<F>,request:&Request)->Result<Reply>{match handle(library,create,request){Err(Error::Invalid)=>web::failure(400,"Invalid native file mutation"),result=>result}}
fn handle<F:AtomicReplace>(library:&mut Library<F>,create:Create<F>,request:&Request)->Result<Reply>{
    if request.method!=b"POST"{return web::failure(501,"Native file mutation method is not installed");}
    let object=Object::parse(&request.body)?;let path=object.string("path")?;
    let endpoint=request.path.split(|byte|*byte==b'?').next().unwrap_or(b"");
    if endpoint==b"/api/files/delete"{
        let kind=match library.removal_kind(path){Ok(kind)=>kind,Err(error)=>return failure(error)};
        let response=success(if kind==NodeKind::Directory{"Folder deleted"}else{"File deleted"})?;return match library.remove_entry(path){Ok(())=>Ok(response),Err(error)=>failure(error)};
    }
    let folder=match object.get("type"){Some(Scalar::String(kind))=>kind=="folder",None=>false,_=>return Err(Error::Invalid)};
    if folder{let response=success("Folder created")?;return match library.create_directory(path){Ok(())=>Ok(response),Err(error)=>failure(error)};}
    if object.get("base64Content").is_some(){return web::failure(501,"Native base64 file creation is not installed");}
    let content=object.string("content")?;let response=success("File saved")?;match create(library,path,content){Ok(())=>Ok(response),Err(error)=>failure(error)}
}
