//! Session-private structural snapshots under exclusive volume ownership.
//! A journal lease permits dirty-volume reads; it is not the cache ownership
//! boundary. Cold sessions validate disk authority, and mutations clear the
//! admitted epoch before I/O. FIFO eviction bounds retained allocation.
extern crate alloc;
use alloc::{
    collections::{BTreeMap, VecDeque},
    vec::Vec,
};
use aluminos_block::ReadBuffer;
use crate::Inode;
const LIMIT: usize = 4096;
#[derive(Default)]
pub(crate) struct LookupCache {
    entries: BTreeMap<u32, BTreeMap<Vec<u8>, Option<u32>>>,
    entry_count: usize,
    entry_order: VecDeque<(u32, Vec<u8>)>,
    inodes: BTreeMap<u32, Inode>,
    inode_order: VecDeque<u32>,
    authority: Option<ReadBuffer>,
}
impl LookupCache {
    pub fn clear(&mut self) {
        self.entries.clear();
        self.entry_count = 0;
        self.entry_order.clear();
        self.inodes.clear();
        self.inode_order.clear();
        self.authority = None;
    }
    /// Targeted invalidation for a single directory entry mutation (create/symlink/unlink):
    /// clears admission authority (superblock counters change), removes the mutated
    /// `(parent, name)` entry and the modified `parent` inode, while retaining all
    /// unaffected ancestor directories and sibling entries.
    pub fn invalidate_entry(&mut self, parent: u32, name: &[u8]) {
        self.authority = None;
        self.inodes.remove(&parent);
        let mut empty = false;
        if let Some(dir) = self.entries.get_mut(&parent) {
            if let Some(removed) = dir.remove(name) {
                self.entry_count = self.entry_count.saturating_sub(1);
                if let Some(target) = removed {
                    self.inodes.remove(&target);
                }
            }
            empty = dir.is_empty();
        }
        if empty {
            self.entries.remove(&parent);
        }
    }
    /// Targeted invalidation for an inode mutation, allocation, or unlink:
    /// clears admission authority, removes the cached inode, and drops any
    /// cached child entries keyed by this inode (in case a directory inode
    /// was removed or reused).
    pub fn invalidate_inode(&mut self, inode: u32) {
        self.authority = None;
        self.inodes.remove(&inode);
        if let Some(children) = self.entries.remove(&inode) {
            self.entry_count = self.entry_count.saturating_sub(children.len());
        }
    }
    /// Replace the cached superblock authority snapshot after an owned journal
    /// mutation commits a new superblock, preserving cached ancestor directories
    /// and inodes without forcing a full cold re-read from root inode 2.
    pub fn set_authority(&mut self, superblock: &[u8]) {
        let mut bytes = Vec::new();
        if bytes.try_reserve_exact(superblock.len()).is_ok() {
            bytes.extend_from_slice(superblock);
            let mut owner = ReadBuffer::from(bytes);
            if let Ok(shared) = owner.share() {
                self.authority = Some(shared);
            }
        }
    }
    pub fn authority(&mut self, superblock: &[u8]) -> Result<(), crate::Error> {
        if let Some(authority) = &self.authority {
            if authority.as_ref() != superblock {
                return Err(crate::Error::Corrupt);
            }
        } else {
            // Optional cache ownership uses the same fallible immutable backing
            // as completed reads. Failure leaves ordinary disk lookup available.
            let mut bytes = Vec::new();
            if bytes.try_reserve_exact(superblock.len()).is_ok() {
                bytes.extend_from_slice(superblock);
                let mut owner = ReadBuffer::from(bytes);
                if let Ok(shared) = owner.share() {
                    self.authority = Some(shared);
                }
            }
        }
        Ok(())
    }
    pub fn initial(&self, number: u32) -> Option<(Inode, ReadBuffer)> {
        let authority = self.authority.as_ref()?;
        let inode = self.inode(number)?;
        Some((inode, authority.clone()))
    }
    pub fn get(&self, parent: u32, name: &[u8]) -> Option<Option<u32>> {
        self.entries.get(&parent)?.get(name).copied()
    }
    pub fn insert(&mut self, parent: u32, name: &[u8], target: Option<u32>) {
        if name.len() > 255 || self.get(parent, name).is_some() {
            return;
        }
        let mut key = Vec::new();
        if key.try_reserve_exact(name.len()).is_err() {
            return;
        }
        key.extend_from_slice(name);
        while self.entry_count >= LIMIT {
            let Some((old_parent, old_name)) = self.entry_order.pop_front() else {
                self.entries.clear();
                self.entry_count = 0;
                break;
            };
            let mut empty = false;
            if let Some(dir) = self.entries.get_mut(&old_parent) {
                if dir.remove(old_name.as_slice()).is_some() {
                    self.entry_count = self.entry_count.saturating_sub(1);
                }
                empty = dir.is_empty();
            }
            if empty {
                self.entries.remove(&old_parent);
            }
        }
        if self.entry_order.try_reserve(1).is_ok() {
            let order_key = key.clone();
            self.entry_order.push_back((parent, order_key));
            self.entries.entry(parent).or_default().insert(key, target);
            self.entry_count += 1;
        }
    }
    pub fn inode(&self, number: u32) -> Option<Inode> {
        self.inodes.get(&number).cloned()
    }
    pub fn remember(&mut self, inode: &Inode) {
        if let Some(existing) = self.inodes.get_mut(&inode.number) {
            *existing = inode.clone();
            return;
        }
        while self.inodes.len() >= LIMIT {
            let Some(oldest) = self.inode_order.pop_front() else {
                self.inodes.clear();
                break;
            };
            self.inodes.remove(&oldest);
        }
        if self.inode_order.try_reserve(1).is_ok() {
            self.inode_order.push_back(inode.number);
            self.inodes.insert(inode.number, inode.clone());
        }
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
        assert_eq!(c.entry_count,LIMIT);
        assert_eq!(c.get(0,b"name"),None);
        assert_eq!(c.get(LIMIT as u32,b"name"),Some(Some(12)));
    }
    #[test]
    fn targeted_invalidation_preserves_ancestors_and_clears_authority(){
        let mut c=LookupCache::default();
        c.authority(b"epoch-1").unwrap();
        c.insert(2,b"home",Some(10));
        c.insert(10,b"d0",Some(20));
        c.insert(20,b"f0",None);
        c.insert(20,b"f1",Some(31));
        c.invalidate_entry(20,b"f0");
        assert!(c.authority.is_none());
        assert_eq!(c.get(20,b"f0"),None);
        assert_eq!(c.get(20,b"f1"),Some(Some(31)));
        assert_eq!(c.get(2,b"home"),Some(Some(10)));
        assert_eq!(c.get(10,b"d0"),Some(Some(20)));
        c.authority(b"epoch-2").unwrap();
        c.invalidate_inode(31);
        assert!(c.authority.is_none());
        assert_eq!(c.get(20,b"f1"),Some(Some(31)));
    }
}
