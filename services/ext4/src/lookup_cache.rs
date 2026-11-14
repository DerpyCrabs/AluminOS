//! Session-private structural snapshots. FIFO eviction bounds retained allocation.
extern crate alloc;
use alloc::vec::Vec;
use crate::Inode;
const LIMIT:usize=128;
#[derive(Default)]
pub(crate) struct LookupCache { entries:Vec<(u32,Vec<u8>,Option<u32>)>, inodes:Vec<Inode>, authority:Vec<u8> }
impl LookupCache {
    pub fn clear(&mut self){self.entries.clear();self.inodes.clear();self.authority.clear();}
    pub fn authority(&mut self,superblock:&[u8])->Result<(),crate::Error>{
        if !self.authority.is_empty() && self.authority!=superblock{return Err(crate::Error::Corrupt)}
        if self.authority.is_empty() && self.authority.try_reserve_exact(superblock.len()).is_ok(){self.authority.extend_from_slice(superblock);}
        Ok(())
    }
    pub fn initial(&self,number:u32)->Option<(Inode,Vec<u8>)>{
        if self.authority.is_empty(){return None}
        let inode=self.inode(number)?;
        let mut authority=Vec::new();authority.try_reserve_exact(self.authority.len()).ok()?;authority.extend_from_slice(&self.authority);
        Some((inode,authority))
    }
    pub fn get(&self,parent:u32,name:&[u8])->Option<Option<u32>>{self.entries.iter().find(|e|e.0==parent&&e.1==name).map(|e|e.2)}
    pub fn insert(&mut self,parent:u32,name:&[u8],target:Option<u32>){
        if name.len()>255||self.get(parent,name).is_some(){return}
        let mut key=Vec::new();if key.try_reserve_exact(name.len()).is_err(){return}key.extend_from_slice(name);
        if self.entries.len()==LIMIT{self.entries.remove(0);}
        if self.entries.try_reserve_exact(1).is_ok(){self.entries.push((parent,key,target));}
    }
    pub fn inode(&self,number:u32)->Option<Inode>{self.inodes.iter().find(|i|i.number==number).cloned()}
    pub fn remember(&mut self,inode:&Inode){
        if self.inode(inode.number).is_some(){return}
        if self.inodes.len()==LIMIT{self.inodes.remove(0);}
        if self.inodes.try_reserve_exact(1).is_ok(){self.inodes.push(inode.clone());}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_names_negative_and_mutation_boundary(){
        let mut c=LookupCache::default();
        c.insert(2,b"foo",None);c.insert(3,b"foo",Some(7));
        assert_eq!(c.get(2,b"foo"),Some(None));
        assert_eq!(c.get(3,b"foo"),Some(Some(7)));
        assert_eq!(c.get(2,b"Foo"),None);
        c.clear();c.insert(2,b"foo",Some(9));
        assert_eq!(c.get(2,b"foo"),Some(Some(9)));
        c.clear();assert_eq!(c.get(2,b"foo"),None);
    }
    #[test]
    fn bounded_fifo_eviction(){
        let mut c=LookupCache::default();
        for parent in 0..=LIMIT as u32{c.insert(parent,b"name",Some(12));}
        assert_eq!(c.entries.len(),LIMIT);
        assert_eq!(c.get(0,b"name"),None);
        assert_eq!(c.get(LIMIT as u32,b"name"),Some(Some(12)));
    }
}
