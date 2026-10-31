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
pub enum Operation<'a>{ViewMode(&'a str,ViewMode),Sort(&'a str,Sort),AutoSave(&'a str,AutoSave),Columns(Scope,Columns),Transition(Transition)}
pub struct Preferences{revision:u64,modes:Vec<(String,ViewMode)>,sorts:Vec<(String,Sort)>,auto_save:Vec<(String,AutoSave)>,media:Columns,workspace:Columns,transition:Transition}
pub struct Update{base:u64,value:Preferences}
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
        let mut value=Self{revision:next,modes:copy(&self.modes)?,sorts:copy(&self.sorts)?,auto_save:copy(&self.auto_save)?,media:self.media,workspace:self.workspace,transition:self.transition};
        match operation{Operation::ViewMode(path,mode)=>put(&mut value.modes,path,mode)?,Operation::Sort(path,sort)=>put(&mut value.sorts,path,sort)?,Operation::AutoSave(path,setting)=>{if path.is_empty(){return Err(Error::Path);}put(&mut value.auto_save,path,setting)?;},Operation::Columns(scope,columns)=>match scope{Scope::Media=>value.media=columns,Scope::Workspace=>value.workspace=columns},Operation::Transition(transition)=>value.transition=transition}
        Ok(Update{base:self.revision,value})
    }
    pub fn commit(&mut self,update:Update)->Result<(),Error>{if update.base!=self.revision{return Err(Error::State);}*self=update.value;Ok(())}
}
impl Default for Preferences{fn default()->Self{Self::new()}}
