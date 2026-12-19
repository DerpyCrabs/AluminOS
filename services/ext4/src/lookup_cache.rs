//! Session-private structural snapshots under exclusive volume ownership.
//! A journal lease permits dirty-volume reads; it is not the cache ownership
//! boundary. Cold sessions validate disk authority, and mutations clear the
//! admitted epoch before I/O. FIFO eviction bounds retained allocation.
extern crate alloc;
use crate::{Inode, e4m_ffi as ffi};
use alloc::vec::Vec;
use aluminos_block::ReadBuffer;

#[derive(Default)]
pub(crate) struct LookupCache {
    cache: ffi::Cache,
    // Resolvers clone the same immutable backing across a warm walk.
    authority: Option<ReadBuffer>,
}
impl LookupCache {
    pub fn clear(&mut self) {
        self.cache.clear();
        self.authority = None;
    }
    pub fn invalidate_entry(&mut self, parent: u32, name: &[u8]) {
        self.cache.invalidate(parent, name, false);
        self.authority = None;
    }
    pub fn invalidate_inode(&mut self, inode: u32) {
        self.cache.invalidate(inode, &[], true);
        self.authority = None;
    }
    pub fn set_authority(&mut self, superblock: &[u8]) {
        self.authority = None;
        if self.cache.authority(superblock, true).is_ok() {
            self.share(superblock);
        }
    }
    pub fn authority(&mut self, superblock: &[u8]) -> Result<(), crate::Error> {
        self.cache.authority(superblock, false)?;
        if self.authority.is_none() {
            self.share(superblock);
        }
        Ok(())
    }
    fn share(&mut self, data: &[u8]) {
        let mut bytes = Vec::new();
        if bytes.try_reserve_exact(data.len()).is_ok() {
            bytes.extend_from_slice(data);
            self.authority = ReadBuffer::from(bytes).share().ok();
        }
    }
    pub fn initial(&self, number: u32) -> Option<(Inode, ReadBuffer)> {
        let snapshot = self.cache.inode(number, true)?;
        Some((decode(number, snapshot)?, self.authority.clone()?))
    }
    pub fn get(&self, parent: u32, name: &[u8]) -> Option<Option<u32>> {
        self.cache.lookup(parent, name)
    }
    pub fn insert(&mut self, parent: u32, name: &[u8], target: Option<u32>) {
        self.cache.insert(parent, name, target);
    }
    pub fn inode(&self, number: u32) -> Option<Inode> {
        decode(number, self.cache.inode(number, false)?)
    }
    pub fn remember(&mut self, inode: &Inode) {
        // Encode the metadata words in the same order as metadata::from_values.
        // Never expose Rust padding or the layout of Option<Timestamp> to C.
        let m = inode.metadata;
        let created = m.created.unwrap_or(crate::Timestamp {
            seconds: 0,
            nanoseconds: 0,
        });
        let fields = [
            m.mode as u64,
            m.uid as u64,
            m.gid as u64,
            m.links as u64,
            m.size,
            m.sectors,
            m.generation as u64,
            m.accessed.seconds as u64,
            m.accessed.nanoseconds as u64,
            m.modified.seconds as u64,
            m.modified.nanoseconds as u64,
            m.changed.seconds as u64,
            m.changed.nanoseconds as u64,
            created.seconds as u64,
            created.nanoseconds as u64,
            m.created.is_some() as u64,
            m.inode as u64,
            inode.mode as u64,
            inode.size,
            inode.seed as u64,
            inode.flags as u64,
            inode.disk_block,
            inode.disk_offset as u64,
        ]
        .map(u64::to_le_bytes);
        let mut data = [0; HEADER + 60 + 256];
        data[..HEADER].copy_from_slice(fields.as_flattened());
        data[HEADER..HEADER + 60].copy_from_slice(&inode.root);
        data[HEADER + 60..].copy_from_slice(&inode.raw);
        self.cache.remember(inode.number, &data);
    }
}

const HEADER: usize = 23 * 8;
fn decode(number: u32, data: &[u8]) -> Option<Inode> {
    if data.len() != HEADER + 60 + 256 {
        return None;
    }
    let fields: [u64; 23] =
        core::array::from_fn(|i| u64::from_le_bytes(data[i * 8..][..8].try_into().unwrap()));
    Some(Inode {
        metadata: crate::metadata::from_values(fields[16] as u32, fields[..16].try_into().ok()?),
        number,
        mode: fields[17] as u16,
        size: fields[18],
        seed: fields[19] as u32,
        flags: fields[20] as u32,
        disk_block: fields[21],
        disk_offset: fields[22] as usize,
        root: data[HEADER..HEADER + 60].try_into().ok()?,
        raw: data[HEADER + 60..].try_into().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const LIMIT: usize = 4096;
    #[test]
    fn exact_names_negative_and_mutation_boundary() {
        let mut c = LookupCache::default();
        c.insert(2, b"foo", None);
        c.insert(3, b"foo", Some(7));
        assert_eq!(c.get(2, b"foo"), Some(None));
        assert_eq!(c.get(3, b"foo"), Some(Some(7)));
        assert_eq!(c.get(2, b"Foo"), None);
        c.clear();
        c.insert(2, b"foo", Some(9));
        assert_eq!(c.get(2, b"foo"), Some(Some(9)));
        c.clear();
        assert_eq!(c.get(2, b"foo"), None);
    }
    #[test]
    fn authority_snapshot_survives_invalidation_without_becoming_current() {
        let mut c = LookupCache::default();
        c.authority(b"admitted").unwrap();
        let old = c.authority.as_ref().unwrap().clone();
        assert_eq!(c.authority(b"changed"), Err(crate::Error::Corrupt));
        c.clear();
        c.authority(b"new owner epoch").unwrap();
        assert_eq!(old.as_ref(), b"admitted");
        assert_eq!(c.authority.as_ref().unwrap().as_ref(), b"new owner epoch");
    }
    #[test]
    fn cold_remount_and_failed_mutation_require_readmission() {
        let mut c = LookupCache::default();
        assert!(c.initial(2).is_none());
        c.authority(b"checked mount").unwrap();
        c.insert(2, b"missing", None);
        // Mutation invalidation precedes I/O, so even failed writes cannot
        // preserve a negative lookup or the previous admission authority.
        c.clear();
        assert!(c.authority.is_none());
        assert_eq!(c.get(2, b"missing"), None);
        assert!(c.initial(2).is_none());
        c.authority(b"remounted volume").unwrap();
        assert_eq!(
            c.authority(b"corrupt authority"),
            Err(crate::Error::Corrupt)
        );
        assert_eq!(c.authority.as_ref().unwrap().as_ref(), b"remounted volume");
    }
    #[test]
    fn bounded_fifo_eviction() {
        let mut c = LookupCache::default();
        for parent in 0..=LIMIT as u32 {
            c.insert(parent, b"name", Some(12));
        }
        assert_eq!(
            (0..=LIMIT as u32)
                .filter(|&p| c.get(p, b"name").is_some())
                .count(),
            LIMIT
        );
        assert_eq!(c.get(0, b"name"), None);
        assert_eq!(c.get(LIMIT as u32, b"name"), Some(Some(12)));
    }
    #[test]
    fn targeted_invalidation_preserves_ancestors_and_clears_authority() {
        let mut c = LookupCache::default();
        c.authority(b"epoch-1").unwrap();
        c.insert(2, b"home", Some(10));
        c.insert(10, b"d0", Some(20));
        c.insert(20, b"f0", None);
        c.insert(20, b"f1", Some(31));
        c.invalidate_entry(20, b"f0");
        assert!(c.authority.is_none());
        assert_eq!(c.get(20, b"f0"), None);
        assert_eq!(c.get(20, b"f1"), Some(Some(31)));
        assert_eq!(c.get(2, b"home"), Some(Some(10)));
        assert_eq!(c.get(10, b"d0"), Some(Some(20)));
        c.authority(b"epoch-2").unwrap();
        c.invalidate_inode(31);
        assert!(c.authority.is_none());
        assert_eq!(c.get(20, b"f1"), Some(Some(31)));
    }
}
