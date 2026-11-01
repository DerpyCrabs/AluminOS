//! Copied rename/copy wire contracts. Plans own reply and event bytes before
//! invoking the typed native mutation; this module has no window registry.
use alloc::{string::String,vec::Vec};
use aluminos_derp::local::Reply;
use aluminos_filesystem::TransferMode;
use aluminos_http::client::Request;
use crate::{web,web_json::{Error,Object,Output}};
pub(crate) struct Plan{pub source:String,pub destination:String,pub mode:TransferMode,pub reply:Reply,pub events:Vec<u8>}
fn owned(value:&str)->Result<String,Error>{let mut out=String::new();out.try_reserve_exact(value.len()).map_err(|_|Error::Capacity)?;out.push_str(value);Ok(out)}
fn changed(out:&mut Output,path:&str)->Result<(),Error>{
    out.bytes(b"data: {\"type\":\"files-changed\",\"directory\":")?;out.quote(path.rsplit_once('/').map(|(parent,_)|parent).unwrap_or(""))?;
    out.bytes(b",\"path\":")?;out.quote(path)?;out.bytes(b"}\n\n")
}
pub(crate) fn prepare(request:&Request,rename:bool)->Result<Plan,Error>{
    let object=Object::parse(&request.body)?;
    let source=owned(object.string(if rename{"oldPath"}else{"sourcePath"})?)?;
    let destination=if rename{owned(object.string("newPath")?)?}else{
        let directory=object.string("destinationDir")?;
        let name=source.rsplit('/').next().ok_or(Error::Invalid)?;
        let mut path=owned(directory)?;path.try_reserve(name.len().checked_add(1).ok_or(Error::Capacity)?).map_err(|_|Error::Capacity)?;
        if !directory.is_empty(){path.push('/');}path.push_str(name);path
    };
    if source.is_empty()||destination.is_empty(){return Err(Error::Invalid);}
    let mut body=Output::new();body.bytes(b"{\"success\":true,\"message\":")?;body.quote(if rename{"Renamed successfully"}else{"Copied successfully"})?;body.bytes(b"}")?;
    let reply=web::json(body)?;
    let events=events(&source,&destination,if rename{TransferMode::Move}else{TransferMode::Copy})?;
    Ok(Plan{source,destination,mode:if rename{TransferMode::Move}else{TransferMode::Copy},reply,events})

}

pub(crate) fn events(source:&str,destination:&str,mode:TransferMode)->Result<Vec<u8>,Error>{
    let mut events=Output::new();
    if mode==TransferMode::Move{events.bytes(b"data: {\"type\":\"path-moved\",\"oldPath\":")?;events.quote(source)?;events.bytes(b",\"newPath\":")?;events.quote(destination)?;events.bytes(b"}\n\n")?;changed(&mut events,source)?;}
    changed(&mut events,destination)?;Ok(events.0)
}

pub(crate) fn removed(path:&str)->Result<Vec<u8>,Error>{let mut out=Output::new();out.bytes(b"data: {\"type\":\"path-removed\",\"path\":")?;out.quote(path)?;out.bytes(b"}\n\n")?;changed(&mut out,path)?;Ok(out.0)}
