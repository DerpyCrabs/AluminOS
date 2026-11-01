//! Copied file-job HTTP/JSON boundary. Native records/steps stay typed and owned.
use alloc::{string::String,vec::Vec};
use aluminos_derp::{file_jobs::{Jobs,Job,Id,Status,Conflict,Error as JobError},native_backend::{Library,BackendError},local::Reply};
use aluminos_filesystem::{Filesystem,TransferMode};
use aluminos_http::client::Request;
use crate::{web,web_json::{Error,Object,Output,Scalar}};
type Result<T>=core::result::Result<T,Error>;
fn normalized(raw:&str)->Result<String>{let raw=raw.trim_matches(&['/','\\'][..]);let mut result=String::new();result.try_reserve_exact(raw.len()).map_err(|_|Error::Capacity)?;for ch in raw.chars(){result.push(if ch=='\\'{'/'}else{ch});}Ok(result)}
fn choice(value:&str)->Result<Conflict>{match value{"ask"=>Ok(Conflict::Ask),"skip"=>Ok(Conflict::Skip),"replace"=>Ok(Conflict::Replace),"keepBoth"=>Ok(Conflict::KeepBoth),_=>Err(Error::Invalid)}}
fn failure(error:JobError)->Result<Reply>{match error{JobError::Capacity=>Err(Error::Capacity),JobError::Backend(error)=>web::backend(error),JobError::Invalid=>web::failure(400,"Invalid native file operation"),JobError::Stale=>web::failure(409,"Native file operation is stale"),JobError::Exhausted=>web::failure(500,"Native file operation counter exhausted")}}
fn id(out:&mut Output,id:Id)->Result<()>{out.bytes(b"\"local-")?;out.number(id.generation().0)?;out.bytes(b"-")?;out.number(id.serial())?;out.bytes(b"\"")}
fn success()->Result<Reply>{let mut out=Output::new();out.bytes(b"{\"success\":true}")?;web::json(out)}
fn message(error:BackendError)->&'static str{match error{BackendError::Capacity=>"Native capacity unavailable",BackendError::Missing=>"Source does not exist",BackendError::Conflict=>"Destination already exists",BackendError::ReadOnly=>"Path is not editable",BackendError::Path=>"Invalid native path",BackendError::NotDirectory=>"Destination is not a directory",BackendError::TooLarge=>"Logical file size overflow",BackendError::Exhausted=>"Native revision exhausted",_=>"Native storage operation failed"}}
fn progress(out:&mut Output,job:&Job)->Result<()>{
    out.bytes(b"{\"id\":")?;id(out,job.id())?;out.bytes(b",\"operation\":")?;out.quote(match job.mode(){TransferMode::Copy=>"copy",TransferMode::Move=>"move"})?;
    out.bytes(b",\"status\":")?;out.quote(match job.status(){Status::Queued=>"queued",Status::Running=>"running",Status::Conflict=>"conflict",Status::Completed=>"completed",Status::Cancelled=>"cancelled",Status::Failed=>"failed"})?;
    out.bytes(b",\"total\":")?;out.number(job.total()as u64)?;out.bytes(b",\"completed\":")?;out.number(job.completed()as u64)?;out.bytes(b",\"skipped\":")?;out.number(job.skipped()as u64)?;out.bytes(b",\"bytes\":")?;out.number(job.bytes())?;
    out.bytes(b",\"current\":")?;out.quote(job.current())?;out.bytes(b",\"conflict\":")?;match job.conflict(){Some(path)=>out.quote(path)?,None=>out.bytes(b"null")?};out.bytes(b",\"errors\":[")?;
    for(index,error)in job.errors().iter().enumerate(){if index!=0{out.bytes(b",")?;}out.bytes(b"{\"path\":")?;out.quote(job.source(error.index).unwrap_or(""))?;out.bytes(b",\"message\":")?;out.quote(message(error.error))?;out.bytes(b"}")?;}out.bytes(b"]}")
}
pub(crate) fn dispatch<F:Filesystem>(jobs:&mut Jobs,library:&mut Library<F>,request:&Request)->Result<Reply>{
    match handle(jobs,library,request){Err(Error::Invalid)=>web::failure(400,"Invalid native file operation JSON"),result=>result}
}
fn handle<F:Filesystem>(jobs:&mut Jobs,library:&mut Library<F>,request:&Request)->Result<Reply>{
    let path=request.path.split(|b|*b==b'?').next().unwrap_or(b"");
    if path==b"/api/file-jobs"{
        if request.method==b"GET"{let mut out=Output::new();out.bytes(b"[")?;for(index,job)in jobs.records().iter().enumerate(){if index!=0{out.bytes(b",")?;}progress(&mut out,job)?;}out.bytes(b"]")?;return web::json(out);}
        if request.method!=b"POST"{return web::failure(501,"Native file operation method is not installed");}
        let object=Object::parse(&request.body)?;
        let mode=match object.string("operation")?{"copy"=>TransferMode::Copy,"move"=>TransferMode::Move,_=>return web::failure(501,"Native file operation is not installed")};
        let input=object.strings("paths")?;let mut paths=Vec::new();paths.try_reserve_exact(input.len()).map_err(|_|Error::Capacity)?;for path in input{paths.push(normalized(path)?);}
        let destination=normalized(match object.get("destination"){None=>"",Some(Scalar::String(value))=>value,_=>return Err(Error::Invalid)})?;
        let conflict=match object.get("conflict"){None=>Conflict::Ask,Some(Scalar::String(value))=>choice(value)?,_=>return Err(Error::Invalid)};
        let admission=match jobs.prepare(library,mode,&paths,&destination,conflict){Ok(admission)=>admission,Err(error)=>return failure(error)};
        let mut out=Output::new();out.bytes(b"{\"id\":")?;id(&mut out,admission.id())?;out.bytes(b"}")?;let response=web::json(out)?;
        return match jobs.commit(admission){Ok(_)=>Ok(response),Err(error)=>failure(error)};
    }
    let Some(tail)=path.strip_prefix(b"/api/file-jobs/")else{return web::failure(404,"Operation not found");};
    let split=tail.iter().position(|b|*b==b'/').unwrap_or(tail.len());let name=&tail[..split];let action=&tail[split..];
    // Compare against canonical generated spelling; leading zeros, malformed
    // identifiers and other generations cannot alias a current native record.
    let mut selected=None;for job in jobs.records(){let mut spelling=Output::new();id(&mut spelling,job.id())?;if spelling.0.get(1..spelling.0.len()-1)==Some(name){selected=Some(job.id());break;}}
    let Some(selected)=selected else{return web::failure(404,"Operation not found");};
    if request.method==b"GET"&&action.is_empty(){let mut out=Output::new();progress(&mut out,jobs.get(selected).ok_or(Error::Invalid)?)?;return web::json(out);}
    if request.method!=b"POST"{return web::failure(501,"Native file operation method is not installed");}
    if action==b"/cancel"{let response=success()?;return match jobs.cancel(selected){Ok(())=>Ok(response),Err(error)=>failure(error)};}
    if action==b"/conflict"{let object=Object::parse(&request.body)?;let choice=choice(object.string("choice")?)?;let all=match object.get("all"){None=>false,Some(Scalar::Bool(value))=>*value,_=>return Err(Error::Invalid)};let response=success()?;return match jobs.decide(selected,choice,all){Ok(())=>Ok(response),Err(error)=>failure(error)};}
    web::failure(404,"Operation not found")
}
