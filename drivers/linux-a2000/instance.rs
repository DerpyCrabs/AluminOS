// SPDX-License-Identifier: GPL-2.0
//! C67D instance memory for display DMA objects. See AluminOS instance.derp.
//! Populate while CPU-owned, before transferring the complete table to RM.
#![forbid(unsafe_code)]

/// The first 8 KiB are a 1024-entry RAMHT followed by 32-byte context objects.
pub(crate) type Table = [u32; 16384];

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Error {
    Invalid,
    Duplicate,
    Full,
}

/// The DMA aperture is encoded in 256-byte units with an inclusive last byte.
pub(crate) struct Binding {
    pub(crate) client: u32,
    pub(crate) channel: u8,
    pub(crate) handle: u32,
    pub(crate) address: u64,
    pub(crate) size: u64,
    pub(crate) video: bool,
    pub(crate) tiled: bool,
}

impl Binding {
    fn slot(&self) -> usize {
        let key = u64::from(self.handle)
            | (u64::from(self.client & 0x3fff) << 32)
            | (u64::from(self.channel) << 46);
        ((key ^ (key >> 10) ^ (key >> 20) ^ (key >> 30) ^ (key >> 40) ^ (key >> 50)) & 1023)
            as usize
    }

    /// Reject duplicate keys before publishing either the object or its hash.
    pub(crate) fn insert(&self, table: &mut Table) -> Result<(), Error> {
        let end = self.address.checked_add(self.size).ok_or(Error::Invalid)?;
        if self.handle == 0
            || self.channel >= 128
            || self.size == 0
            || (self.address | self.size) & 4095 != 0
            || end > 1 << 40
        {
            return Err(Error::Invalid);
        }
        let (hash, objects) = table.split_at_mut(2048);
        let tag = (self.client & 0x3fff) | (u32::from(self.channel) << 25);
        if hash
            .chunks_exact(2)
            .any(|p| p[0] == self.handle && p[1] & 0xfe003fff == tag)
        {
            return Err(Error::Duplicate);
        }
        let index = (0..1024)
            .map(|i| (self.slot() + i) % 1024 * 2)
            .find(|&at| hash[at] == 0)
            .ok_or(Error::Full)?;
        let (number, words) = objects
            .chunks_exact_mut(8)
            .enumerate()
            .find(|(_, words)| words.iter().all(|word| *word == 0))
            .ok_or(Error::Full)?;
        words[0] = if self.video { 5 } else { 7 } | (u32::from(self.tiled) << 20);
        words[1] = (self.address >> 8) as u32;
        words[3] = ((end - 1) >> 8) as u32;
        hash[index] = self.handle;
        hash[index + 1] = tag | ((number as u32 + 256) << 14);
        Ok(())
    }

    /// Remove a previously inserted `(client, channel, handle)` entry and
    /// preserve linear-probe lookup reachability for subsequent entries.
    pub(crate) fn remove(
        client: u32,
        channel: u8,
        handle: u32,
        table: &mut Table,
    ) -> Result<(), Error> {
        if handle == 0 || channel >= 128 {
            return Err(Error::Invalid);
        }
        let (hash, objects) = table.split_at_mut(2048);
        let tag = (client & 0x3fff) | (u32::from(channel) << 25);
        let key = u64::from(handle)
            | (u64::from(client & 0x3fff) << 32)
            | (u64::from(channel) << 46);
        let start =
            ((key ^ (key >> 10) ^ (key >> 20) ^ (key >> 30) ^ (key >> 40) ^ (key >> 50)) & 1023)
                as usize;

        let mut found = None;
        for i in 0..1024 {
            let slot = (start + i) % 1024;
            let at = slot * 2;
            if hash[at] == 0 {
                break;
            }
            if hash[at] == handle && (hash[at + 1] & 0xfe003fff) == tag {
                found = Some(slot);
                break;
            }
        }
        let Some(mut hole) = found else {
            return Err(Error::Invalid);
        };
        let obj_index = ((hash[hole * 2 + 1] >> 14) & 0x7ff).checked_sub(256);
        if let Some(num) = obj_index {
            let base = (num as usize) * 8;
            if base + 8 <= objects.len() {
                objects[base..base + 8].fill(0);
            }
        }
        hash[hole * 2] = 0;
        hash[hole * 2 + 1] = 0;

        // Backward-shift deletion: pull forward any later entry in this probe
        // cluster whose natural slot precedes or equals the hole.
        let mut cur = (hole + 1) % 1024;
        for _ in 0..1023 {
            let h = hash[cur * 2];
            if h == 0 {
                break;
            }
            let meta = hash[cur * 2 + 1];
            let c_client = meta & 0x3fff;
            let c_channel = (meta >> 25) & 0x7f;
            let c_key = u64::from(h) | (u64::from(c_client) << 32) | (u64::from(c_channel) << 46);
            let natural = ((c_key
                ^ (c_key >> 10)
                ^ (c_key >> 20)
                ^ (c_key >> 30)
                ^ (c_key >> 40)
                ^ (c_key >> 50))
                & 1023) as usize;
            let dist_hole = (hole + 1024 - natural) % 1024;
            let dist_cur = (cur + 1024 - natural) % 1024;
            if dist_hole < dist_cur {
                hash[hole * 2] = h;
                hash[hole * 2 + 1] = meta;
                hash[cur * 2] = 0;
                hash[cur * 2 + 1] = 0;
                hole = cur;
            }
            cur = (cur + 1) % 1024;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_remove_and_reuse_preserve_probe_clusters() {
        let mut table = Box::new([0u32; 16384]);
        // Pick handles that hash to the same RAMHT slot (XOR by 10-bit shift).
        let base_h = 0xc280_0001u32;
        let coll_h = base_h ^ 0x401; // (x ^ (x >> 10)) unchanged!
        let b1 = Binding {
            client: 0x100,
            channel: 1,
            handle: base_h,
            address: 0x1000_0000,
            size: 0x10000,
            video: true,
            tiled: false,
        };
        let b2 = Binding {
            client: 0x100,
            channel: 1,
            handle: coll_h,
            address: 0x2000_0000,
            size: 0x20000,
            video: true,
            tiled: true,
        };
        assert_eq!(b1.slot(), b2.slot());
        b1.insert(&mut table).unwrap();
        b2.insert(&mut table).unwrap();
        assert_eq!(b2.insert(&mut table), Err(Error::Duplicate));

        // Remove the first entry in the collision cluster; b2 must shift back and remain removable.
        Binding::remove(0x100, 1, base_h, &mut table).unwrap();
        assert_eq!(Binding::remove(0x100, 1, base_h, &mut table), Err(Error::Invalid));
        // Context object slot 0 must now be zeroed and reusable.
        assert!(table[2048..2056].iter().all(|&w| w == 0));
        Binding::remove(0x100, 1, coll_h, &mut table).unwrap();
        assert!(table.iter().all(|&w| w == 0));

        // Re-inserting after removal succeeds cleanly.
        b1.insert(&mut table).unwrap();
        b2.insert(&mut table).unwrap();
    }
}
