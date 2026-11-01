//! Prepared changes to EXISTING retained launch/reopen targets. This is not a
//! window registry and never navigates, closes or replaces an active view.
use alloc::{string::String,vec::Vec};
use core::sync::atomic::{AtomicU64,Ordering};
// A monotonic private draft identity, not an app/window registry. Checked
// exhaustion rejects preparation; no wrap can revive a former policy owner.
static NEXT_OWNER:AtomicU64=AtomicU64::new(1);
use crate::{Applications,Windows,AppId,Target,Kind,Phase,Entry,Error,owned_string};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum Mutation<'a>{Move{source:&'a str,destination:&'a str,replace:bool},Remove(&'a str)}
#[derive(Debug)]enum OwnedMutation{Move{source:String,destination:String,replace:bool},Remove(String)}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]enum Effect{None,Move,Invalidate}
#[derive(Debug)]struct Change{id:AppId,before:Target,phase:Phase,next:Option<Target>}
#[derive(Debug)]pub struct ApplicationUpdate{owner:u64,mutation:OwnedMutation,changes:Vec<Change>}
#[derive(Debug)]pub struct WindowUpdate{namespace:String,update:ApplicationUpdate}
#[derive(Debug)]pub enum CommitError<P,E>{Stale(P),Operation{error:E,update:P}}
impl ApplicationUpdate{pub fn affected(&self)->usize{self.changes.len()}}
impl WindowUpdate{pub fn affected(&self)->usize{self.update.affected()}}
fn within(path:&str,prefix:&str)->bool{path==prefix||path.strip_prefix(prefix).is_some_and(|tail|tail.starts_with('/'))}
impl OwnedMutation{
    fn new(mutation:Mutation<'_>)->Result<Self,Error>{
        let valid=crate::native_backend::valid_relative;
        match mutation{
            Mutation::Remove(path)if valid(path,false)=>Ok(Self::Remove(owned_string(path)?)),
            Mutation::Move{source,destination,replace}if valid(source,false)&&valid(destination,false)&&!within(source,destination)&&!within(destination,source)=>Ok(Self::Move{source:owned_string(source)?,destination:owned_string(destination)?,replace}),
            _=>Err(Error::Path),
        }
    }
    fn effect(&self,entry:&Entry)->Effect{
        // An invalidated target names an old file identity. A later file at the
        // same path must not revive or retarget that retained entry.
        if !entry.target_current{return Effect::None;}
        match self{
            Self::Move{source,..}if within(&entry.target.path,source)=>Effect::Move,
            Self::Move{destination,replace:true,..}if within(&entry.target.path,destination)=>Effect::Invalidate,
            Self::Remove(path)if within(&entry.target.path,path)=>Effect::Invalidate,
            _=>Effect::None,
        }
    }
    fn moved(&self,target:&Target)->Result<Target,Error>{
        let Self::Move{source,destination,..}=self else{return Err(Error::State);};
        let suffix=target.path.strip_prefix(source).ok_or(Error::State)?;
        let length=destination.len().checked_add(suffix.len()).ok_or(Error::Capacity)?;
        let mut path=String::new();path.try_reserve_exact(length).map_err(|_|Error::Capacity)?;path.push_str(destination);path.push_str(suffix);
        if !crate::native_backend::valid_relative(&path,false){return Err(Error::Path);}
        let kind=if target.kind==Kind::Directory{Kind::Directory}else{crate::native_backend::media_kind(&path)};
        Ok(Target{path,kind,reader:target.reader})
    }
}
impl Applications{
    /// All target strings/snapshots are owned before any storage operation.
    /// Loading, ready, closing and closed history retain identity and phase.
    pub fn prepare_path_change(&mut self,mutation:Mutation<'_>)->Result<ApplicationUpdate,Error>{
        let mutation=OwnedMutation::new(mutation)?;
        let count=self.entries.iter().filter(|entry|mutation.effect(entry)!=Effect::None).count();
        let mut changes=Vec::new();changes.try_reserve_exact(count).map_err(|_|Error::Capacity)?;
        for entry in &self.entries{
            let effect=mutation.effect(entry);if effect==Effect::None{continue;}
            let before=Target::new(&entry.target.path,entry.target.kind,entry.target.reader)?;
            let next=if effect==Effect::Move{Some(mutation.moved(&entry.target)?)}else{None};
            changes.push(Change{id:entry.id,before,phase:entry.phase,next});
        }
        let owner=if self.path_owner!=0{self.path_owner}else{NEXT_OWNER.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|value|value.checked_add(1)).map_err(|_|Error::Exhausted)?};
        self.path_owner=owner;Ok(ApplicationUpdate{owner,mutation,changes})
    }
    fn accepts_path_change(&self,update:&ApplicationUpdate)->bool{
        if self.path_owner==0||self.path_owner!=update.owner{return false;}
        if self.entries.iter().filter(|entry|update.mutation.effect(entry)!=Effect::None).count()!=update.changes.len(){return false;}
        update.changes.iter().all(|change|self.entries.iter().any(|entry|entry.id==change.id&&entry.target_current&&entry.phase==change.phase&&entry.target==change.before))
    }
    /// Hold this exclusive policy borrow across an atomic native operation.
    /// It must not call foreign code/yield, and must preserve storage on Err.
    /// Publication after success allocates nothing and cannot reject. Neither
    /// invalidation nor retargeting changes view/close/producer lifetimes.
    pub fn commit_path_change_with<T,E>(&mut self,update:ApplicationUpdate,operation:impl FnOnce()->Result<T,E>)->Result<T,CommitError<ApplicationUpdate,E>>{
        if !self.accepts_path_change(&update){return Err(CommitError::Stale(update));}
        let value=match operation(){Ok(value)=>value,Err(error)=>return Err(CommitError::Operation{error,update})};
        for change in update.changes{
            let entry=self.entries.iter_mut().find(|entry|entry.id==change.id).expect("validated exclusive target update");
            match change.next{Some(target)=>entry.target=target,None=>entry.target_current=false}
        }Ok(value)
    }
}
impl Windows{
    pub fn prepare_path_change(&mut self,namespace:&str,mutation:Mutation<'_>)->Result<WindowUpdate,Error>{
        if namespace!=self.service.namespace{return Err(Error::Namespace);}
        let namespace=owned_string(namespace)?;let update=self.service.apps.prepare_path_change(mutation)?;Ok(WindowUpdate{namespace,update})
    }
    pub fn commit_path_change_with<T,E>(&mut self,update:WindowUpdate,operation:impl FnOnce()->Result<T,E>)->Result<T,CommitError<WindowUpdate,E>>{
        if self.service.namespace!=update.namespace{return Err(CommitError::Stale(update));}
        let WindowUpdate{namespace,update}=update;
        self.service.apps.commit_path_change_with(update,operation).map_err(|error|match error{
            CommitError::Stale(update)=>CommitError::Stale(WindowUpdate{namespace,update}),
            CommitError::Operation{error,update}=>CommitError::Operation{error,update:WindowUpdate{namespace,update}},
        })
    }
}
