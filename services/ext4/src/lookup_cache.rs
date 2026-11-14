//! Session-private structural snapshots under exclusive volume ownership.
//! A journal lease permits dirty-volume reads; it is not the cache ownership
//! boundary. Cold sessions validate disk authority, and mutations clear the
//! admitted epoch before I/O. FIFO eviction bounds retained allocation.
extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::ReadBuffer;
use crate::Inode;
const LIMIT:usize=128;
#[derive(Default)]
pub(crate) struct LookupCache { entries:Vec<(u32,Vec<u8>,Option<u32>)>, inodes:Vec<Inode>, authority:Option<ReadBuffer> }
impl LookupCache {
    pub fn clear(&mut self){self.entries.clear();self.inodes.clear();self.authority=None;}
    pub fn authority(&mut self,superblock:&[u8])->Result<(),crate::Error>{
        if let Some(authority)=&self.authority {
            if authority.as_ref()!=superblock{return Err(crate::Error::Corrupt)}
        } else {
            // Optional cache ownership uses the same fallible immutable backing
            // as completed reads. Failure leaves ordinary disk lookup available.
            let mut bytes=Vec::new();
            if bytes.try_reserve_exact(superblock.len()).is_ok(){
                bytes.extend_from_slice(superblock);
                let mut owner=ReadBuffer::from(bytes);
                if let Ok(shared)=owner.share(){self.authority=Some(shared);}
            }
        }
        Ok(())
    }
    pub fn initial(&self,number:u32)->Option<(Inode,ReadBuffer)>{
        let authority=self.authority.as_ref()?;
        let inode=self.inode(number)?;
        Some((inode,authority.clone()))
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
    fn authority_snapshot_survives_invalidation_without_becoming_current(){
        let mut c=LookupCache::default();
        c.authority(b"admitted").unwrap();
        let old=c.authority.as_ref().unwrap().clone();
        assert_eq!(c.authority(b"changed"),Err(crate::Error::Corrupt));
        c.clear();
        c.authority(b"new owner epoch").unwrap();
        assert_eq!(old.as_ref(),b"admitted");
        assert_eq!(c.authority.as_ref().unwrap().as_ref(),b"new owner epoch");
    }
    #[test]
    fn cold_remount_and_failed_mutation_require_readmission(){
        let mut c=LookupCache::default();
        assert!(c.initial(2).is_none());
        c.authority(b"checked mount").unwrap();
        c.insert(2,b"missing",None);
        // Mutation invalidation precedes I/O, so even failed writes cannot
        // preserve a negative lookup or the previous admission authority.
        c.clear();
        assert!(c.authority.is_none());
        assert_eq!(c.get(2,b"missing"),None);
        assert!(c.initial(2).is_none());
        c.authority(b"remounted volume").unwrap();
        assert_eq!(c.authority(b"corrupt replacement"),Err(crate::Error::Corrupt));
        assert_eq!(c.authority.as_ref().unwrap().as_ref(),b"remounted volume");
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
