//! Synchronous owner-only language conversion; no JS/foreign pointers retained.
use crate::{Bytes,NativeServices,Runtime};
use aluminos_derp::{ViewId,connection::{Command,Origin,Failure,Snapshot,ServerChoice,ConnectionState}};
#[repr(C)]
#[derive(Default)]
pub struct Output {
    pub generation:u64,pub state:u32,pub selected:u32,pub pending:u32,pub switching:u32,pub error:u32,pub in_os_available:u32,
    pub origin:*mut u8,pub capacity:usize,pub size:usize,
    pub pending_origin:*mut u8,pub pending_capacity:usize,pub pending_size:usize,
}
fn kind(choice:Option<&ServerChoice>)->u32{match choice{None=>0,Some(ServerChoice::InOs)=>1,Some(ServerChoice::External(_))=>2}}
fn origin(choice:Option<&ServerChoice>)->&str{match choice{Some(ServerChoice::External(origin))=>origin.as_str(),_=>""}}
impl<B:NativeServices> Runtime<B> {
    pub fn connection_snapshot(&self,view:u64)->Result<Snapshot,Failure>{
        let _enter=self.enter().map_err(|_|Failure::Busy)?;self.backend.connection_snapshot(ViewId(view))
    }
    /// # Safety
    /// UTF-8 range is readable/immutable until return. Nothing borrowed escapes.
    pub unsafe fn connection_command(&self,view:u64,action:u32,input:Bytes)->Result<(),Failure>{
        let _enter=self.enter().map_err(|_|Failure::Busy)?;
        let command=match action {
            1=>Command::External(Origin::parse(&unsafe{crate::text(input)}.map_err(|_|Failure::InvalidOrigin)?)?),
            2 if input.size==0=>Command::Disconnect,
            3 if input.size==0=>Command::Retry,
            4 if input.size==0=>Command::InOs,
            _=>return Err(Failure::InvalidOrigin),
        };self.backend.connection_command(ViewId(view),command)
    }
    /// # Safety
    /// Output and its writable byte ranges are valid, aligned and nonoverlapping
    /// for this call. Demand queries do not execute a command or consume state.
    pub unsafe fn connection_into(&self,view:u64,out:*mut Output)->Result<(),Failure>{
        if out.is_null(){return Err(Failure::InvalidOrigin);}
        let snapshot=self.connection_snapshot(view)?;
        let out=unsafe{&mut *out};
        out.generation=snapshot.generation.0;
        out.in_os_available=u32::from(snapshot.in_os_available);
        out.state=match snapshot.state{ConnectionState::Disconnected=>0,ConnectionState::Connecting=>1,ConnectionState::Connected=>2,ConnectionState::Failed=>3};
        out.selected=kind(snapshot.selected.as_ref());out.pending=kind(snapshot.pending.as_ref());out.switching=u32::from(snapshot.switching);out.error=snapshot.error.map_or(0,|error|error as u32);
        let origin=origin(snapshot.selected.as_ref());let pending=origin_of_pending(&snapshot);
        out.size=origin.len();out.pending_size=pending.len();
        if out.capacity<origin.len()||out.pending_capacity<pending.len(){return Err(Failure::Capacity);}
        if (!origin.is_empty()&&out.origin.is_null())||(!pending.is_empty()&&out.pending_origin.is_null()){return Err(Failure::InvalidOrigin);}
        if !origin.is_empty(){unsafe{core::ptr::copy_nonoverlapping(origin.as_ptr(),out.origin,origin.len())};}
        if !pending.is_empty(){unsafe{core::ptr::copy_nonoverlapping(pending.as_ptr(),out.pending_origin,pending.len())};}
        Ok(())
    }
}
fn origin_of_pending(snapshot:&Snapshot)->&str{origin(snapshot.pending.as_ref())}
#[macro_export]
macro_rules! export_derp_connection {
    ($runtime:ident)=>{
        #[unsafe(no_mangle)] pub unsafe extern "C" fn aluminos_derp_v1_connection_command(view:u64,action:u32,input:$crate::Bytes)->u32 {
            match unsafe{$runtime.connection_command(view,action,input)}{Ok(())=>0,Err(error)=>error as u32}
        }
        #[unsafe(no_mangle)] pub unsafe extern "C" fn aluminos_derp_v1_connection_snapshot(view:u64,out:*mut $crate::connection::Output)->u32 {
            match unsafe{$runtime.connection_into(view,out)}{Ok(())=>0,Err(error)=>error as u32}
        }
    }
}
