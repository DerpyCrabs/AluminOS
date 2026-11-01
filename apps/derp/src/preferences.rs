//! Native volatile app preferences. Typed operations and prepared atomic updates;
//! wire names/JSON belong to the app/web personality, never this service.
use alloc::{string::String,vec::Vec};
use crate::{Error,owned_string};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum ViewMode{List,Grid}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum SortField{Name,CreatedDate,ModifiedDate,Type,Size,Favorite,Views}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum Direction{Ascending,Descending}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub struct Sort{pub field:SortField,pub direction:Direction}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub struct AutoSave{pub enabled:bool,pub read_only:Option<bool>}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub struct Columns{pub created_date:bool,pub size:bool,pub favorite:bool,pub views:bool}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum Scope{Media,Workspace}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum Transition{Instant,Fade}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum PathChange<'a>{Move{source:&'a str,destination:&'a str,replace:bool},Remove(&'a str)}
pub enum Operation<'a>{Paths(PathChange<'a>),ViewMode(&'a str,ViewMode),Sort(&'a str,Sort),AutoSave(&'a str,AutoSave),Columns(Scope,Columns),Transition(Transition)}
#[derive(Debug)]pub struct Preferences{revision:u64,modes:Vec<(String,ViewMode)>,sorts:Vec<(String,Sort)>,auto_save:Vec<(String,AutoSave)>,media:Columns,workspace:Columns,transition:Transition}
#[derive(Debug)]pub struct Update{base:u64,value:Preferences}
/// Both rejection variants return the complete uncommitted draft.
#[derive(Debug)]pub enum CommitError<E>{Stale(Update),Operation{error:E,update:Update}}
impl Update{pub fn value(&self)->&Preferences{&self.value}}
fn copy<T:Copy>(source:&[(String,T)])->Result<Vec<(String,T)>,Error>{
    let mut result=Vec::new();result.try_reserve_exact(source.len()).map_err(|_|Error::Capacity)?;
    for(key,value)in source{result.push((owned_string(key)?,*value));}Ok(result)
}
fn put<T>(items:&mut Vec<(String,T)>,path:&str,value:T)->Result<(),Error>{
    if path.chars().any(char::is_control){return Err(Error::Path);}
    if let Some((_,current))=items.iter_mut().find(|(key,_)|key==path){*current=value;return Ok(());}
    let key=owned_string(path)?;items.try_reserve(1).map_err(|_|Error::Capacity)?;items.push((key,value));Ok(())
}
fn within(path:&str,prefix:&str)->bool{path==prefix||path.strip_prefix(prefix).is_some_and(|tail|tail.starts_with('/'))}
fn normalized(value:&str)->Result<String,Error>{let value=value.trim_end_matches(&['/','\\'][..]);let mut result=String::new();result.try_reserve_exact(value.len()).map_err(|_|Error::Capacity)?;for ch in value.chars(){result.push(if ch=='\\'{'/'}else{ch});}Ok(result)}
fn remap<T:Copy>(source:&[(String,T)],change:PathChange<'_>)->Result<Vec<(String,T)>,Error>{
    // Copied JSON maps iterate raw keys in lexical order. Preserve that order
    // for normalized aliases and overwrite collisions at the canonical target.
    let mut ordered=Vec::new();ordered.try_reserve_exact(source.len()).map_err(|_|Error::Capacity)?;for(key,value)in source{ordered.push((key.as_str(),*value));}ordered.sort_unstable_by(|a,b|a.0.cmp(b.0));
    let mut result=Vec::new();result.try_reserve_exact(source.len()).map_err(|_|Error::Capacity)?;
    let mut moved=Vec::new();moved.try_reserve_exact(source.len()).map_err(|_|Error::Capacity)?;
    for(key,value)in ordered{
        let path=normalized(key)?;
        match change{
            PathChange::Remove(prefix)if within(&path,prefix)=>{},
            PathChange::Move{source,destination,..}if within(&path,source)=>{let suffix=&path[source.len()..];let mut target=owned_string(destination)?;target.try_reserve(suffix.len()).map_err(|_|Error::Capacity)?;target.push_str(suffix);moved.push((target,value));},
            PathChange::Move{destination,replace:true,..}if within(&path,destination)=>{},
            _=>result.push((owned_string(key)?,value)),
        }
    }
    for(key,value)in moved{if let Some((_,previous))=result.iter_mut().find(|(path,_)|path==&key){*previous=value;}else{result.push((key,value));}}
    result.sort_unstable_by(|a,b|a.0.cmp(&b.0));
    Ok(result)
}
fn table<T:Copy>(source:&[(String,T)],change:Option<PathChange<'_>>)->Result<Vec<(String,T)>,Error>{match change{Some(change)=>remap(source,change),None=>copy(source)}}
impl Preferences{
    pub const fn new()->Self{Self{revision:1,modes:Vec::new(),sorts:Vec::new(),auto_save:Vec::new(),media:Columns{created_date:false,size:true,favorite:true,views:true},workspace:Columns{created_date:false,size:true,favorite:false,views:false},transition:Transition::Fade}}
    pub fn revision(&self)->u64{self.revision}
    pub fn modes(&self)->&[(String,ViewMode)]{&self.modes}
    pub fn sorts(&self)->&[(String,Sort)]{&self.sorts}
    pub fn auto_save(&self)->&[(String,AutoSave)]{&self.auto_save}
    pub fn columns(&self,scope:Scope)->Columns{match scope{Scope::Media=>self.media,Scope::Workspace=>self.workspace}}
    pub fn transition(&self)->Transition{self.transition}
    /// Reserve a whole private candidate; callers may prepare their complete
    /// success reply before commit. No failed allocation changes current data.
    pub fn prepare(&self,operation:Operation<'_>)->Result<Update,Error>{
        let next=self.revision.checked_add(1).ok_or(Error::Exhausted)?;
        let change=match &operation{Operation::Paths(change)=>{
            let valid=crate::native_backend::valid_relative;
            match *change{PathChange::Remove(path)if valid(path,false)=>{},PathChange::Move{source,destination,..}if valid(source,false)&&valid(destination,false)&&!within(source,destination)&&!within(destination,source)=>{},_=>return Err(Error::Path)}Some(*change)},_=>None};
        let mut value=Self{revision:next,modes:table(&self.modes,change)?,sorts:table(&self.sorts,change)?,auto_save:table(&self.auto_save,change)?,media:self.media,workspace:self.workspace,transition:self.transition};
        match operation{Operation::Paths(_)=>{},Operation::ViewMode(path,mode)=>put(&mut value.modes,path,mode)?,Operation::Sort(path,sort)=>put(&mut value.sorts,path,sort)?,Operation::AutoSave(path,setting)=>{if path.is_empty(){return Err(Error::Path);}put(&mut value.auto_save,path,setting)?;},Operation::Columns(scope,columns)=>match scope{Scope::Media=>value.media=columns,Scope::Workspace=>value.workspace=columns},Operation::Transition(transition)=>value.transition=transition}
        Ok(Update{base:self.revision,value})
    }
    /// Validate before invoking the exclusive typed native storage operation.
    /// No foreign callback or yield belongs in `operation`. Publication after
    /// storage success is allocation-free and cannot subsequently reject.
    pub fn commit_with<T,E>(&mut self,update:Update,operation:impl FnOnce()->Result<T,E>)->Result<T,CommitError<E>>{
        if update.base!=self.revision{return Err(CommitError::Stale(update));}
        match operation(){Ok(value)=>{*self=update.value;Ok(value)},Err(error)=>Err(CommitError::Operation{error,update})}
    }
    pub fn commit(&mut self,update:Update)->Result<(),Error>{if update.base!=self.revision{return Err(Error::State);}*self=update.value;Ok(())}
}
impl Default for Preferences{fn default()->Self{Self::new()}}
