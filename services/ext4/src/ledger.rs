#![forbid(unsafe_code)]
//! Optional admission checks for the serialized writable mount. The disk
//! bitmaps, checksums and journal overlay remain authoritative.
extern crate alloc;
use crate::Error;
use alloc::vec::Vec;

pub type ExtentRun = (u64, u64, u64, bool);

#[derive(Debug)]
pub struct JournalExtentHooks {
    pub journal_begin: fn() -> Result<u64, Error>,
    pub journal_body_durable: fn(u64) -> Result<(), Error>,
    pub journal_commit_durable: fn(u64) -> Result<(), Error>,
    pub journal_checkpoint: fn(u64) -> Result<(), Error>,
    pub journal_abort: fn(),
    pub reserve_blocks: fn(u32, u32, u32) -> Result<(), Error>,
    pub reserve_inode: fn(u32, u32) -> Result<(), Error>,
    pub rollback_allocations: fn() -> Result<(), Error>,
    pub validate_extents: fn(&[ExtentRun], Option<u64>) -> Result<(), Error>,
}

pub(crate) type Hooks = Option<&'static JournalExtentHooks>;

#[derive(Clone, Copy)]
pub(crate) enum Claim {
    Blocks(u32, u32, u32),
    Inode(u32, u32),
}

impl Claim {
    pub(crate) fn admit(
        self,
        hooks: Hooks,
        journal: Option<&mut crate::file::JournalLease>,
    ) -> Result<(), Error> {
        let Some(hooks) = hooks else { return Ok(()) };
        if let Some(journal) = journal {
            journal.claims.reserve(hooks, self)
        } else {
            // The first commit opens the journal and can never be deferred.
            self.reserve(hooks)
        }
    }

    fn group(self) -> u32 {
        match self {
            Self::Blocks(group, _, _) | Self::Inode(group, _) => group,
        }
    }

    fn reserve(self, hooks: &JournalExtentHooks) -> Result<(), Error> {
        // The owner binds up to sixteen distinct real groups to slots 0..16.
        // Never fold disk group numbers modulo the slot count.
        match self {
            Self::Blocks(group, first, len) if len > 0 && first < 32768 && len <= 32768 - first => {
                (hooks.reserve_blocks)(group, first, len)
            }
            Self::Inode(group, index) if index < 32768 => (hooks.reserve_inode)(group, index),
            _ => Err(Error::Corrupt),
        }
    }
}

/// A recoverable failure can discard one operation while earlier deferred
/// operations still own reservations. Replay only their accepted prefix after
/// the owner's all-or-nothing rollback.
#[derive(Default)]
pub(crate) struct Claims {
    entries: Vec<Claim>,
    accepted: usize,
}

impl Claims {
    pub(crate) fn reserve(&mut self, hooks: &JournalExtentHooks, claim: Claim) -> Result<(), Error> {
        self.entries
            .try_reserve(1)
            .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
        claim.reserve(hooks)?;
        self.entries.push(claim);
        Ok(())
    }

    pub(crate) fn defer(&mut self) {
        self.accepted = self.entries.len();
    }

    pub(crate) fn distinct_groups(&self) -> usize {
        let mut seen = [0u32; 16];
        let mut count = 0usize;
        for claim in &self.entries[..self.accepted] {
            let group = claim.group();
            if !seen[..count].contains(&group) {
                if count == seen.len() {
                    return seen.len();
                }
                seen[count] = group;
                count += 1;
            }
        }
        count
    }

    pub(crate) fn needs_flush(&self, additional_claims: usize, additional_groups: usize) -> bool {
        self.accepted != 0
            && (additional_claims > 64usize.saturating_sub(self.accepted)
                || additional_groups > 16usize.saturating_sub(self.distinct_groups()))
    }

    pub(crate) fn rollback(
        hooks: Hooks,
        journal: Option<&mut crate::file::JournalLease>,
    ) -> Result<(), Error> {
        let Some(hooks) = hooks else { return Ok(()) };
        let Some(journal) = journal else {
            return (hooks.rollback_allocations)();
        };
        journal.claims.restore(hooks)
    }

    fn restore(&mut self, hooks: &JournalExtentHooks) -> Result<(), Error> {
        if self.accepted == self.entries.len() {
            return Ok(());
        }
        (hooks.rollback_allocations)()?;
        self.entries.truncate(self.accepted);
        for claim in &self.entries {
            claim.reserve(hooks)?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Runs {
    entries: [ExtentRun; 16],
    count: usize,
}

impl Runs {
    /// Decode a complete leaf after the ext4 codec has validated its shape.
    /// Oversized trees continue through the full disk validators alone.
    pub(crate) fn add_leaf(&mut self, data: &[u8]) -> Result<(), Error> {
        let count = u16::from_le_bytes(data[2..4].try_into().unwrap()) as usize;
        let start = self.count;
        self.count += count;
        if self.count > self.entries.len() {
            return Ok(());
        }
        let bytes = data.get(12..12 + count * 12).ok_or(Error::Corrupt)?;
        for (run, entry) in self.entries[start..self.count]
            .iter_mut()
            .zip(bytes.chunks_exact(12))
        {
            let logical = u32::from_le_bytes(entry[..4].try_into().unwrap());
            let encoded = u16::from_le_bytes(entry[4..6].try_into().unwrap());
            let high = u16::from_le_bytes(entry[6..8].try_into().unwrap());
            let low = u32::from_le_bytes(entry[8..].try_into().unwrap());
            let unwritten = encoded > 32768;
            let len = if unwritten { encoded - 32768 } else { encoded };
            *run = (
                logical.into(),
                u64::from(high) << 32 | u64::from(low),
                len.into(),
                unwritten,
            );
        }
        Ok(())
    }

    pub(crate) fn validate(
        &self,
        hooks: &JournalExtentHooks,
        keep: Option<u64>,
    ) -> Result<(), Error> {
        if let Some(runs) = self.entries.get(..self.count) {
            (hooks.validate_extents)(runs, keep)?;
        }
        Ok(())
    }
}

pub(crate) fn validate_leaf(hooks: Hooks, data: &[u8]) -> Result<(), Error> {
    if let Some(hooks) = hooks {
        let mut runs = Runs::default();
        runs.add_leaf(data)?;
        runs.validate(hooks, None)?;
    }
    Ok(())
}
