#![forbid(unsafe_code)]
//! Optional admission checks for the serialized writable mount. The disk
//! bitmaps, checksums and journal overlay remain authoritative.
use crate::{Error, e4m_ffi as ffi};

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
            ffi::check(ffi::e4m_validate_claim(self.into()))?;
            self.reserve(hooks)
        }
    }

    fn reserve(self, hooks: &JournalExtentHooks) -> Result<(), Error> {
        match self {
            Self::Blocks(group, first, len) => (hooks.reserve_blocks)(group, first, len),
            Self::Inode(group, index) => (hooks.reserve_inode)(group, index),
        }
    }
}
impl From<Claim> for ffi::Claim {
    fn from(claim: Claim) -> Self {
        match claim {
            Claim::Blocks(group, first, len) => Self {
                group,
                first,
                len,
                inode: false,
            },
            Claim::Inode(group, first) => Self {
                group,
                first,
                len: 0,
                inode: true,
            },
        }
    }
}

#[derive(Default)]
pub(crate) struct Claims(ffi::Ledger);
impl Claims {
    pub(crate) fn reserve(
        &mut self,
        hooks: &JournalExtentHooks,
        claim: Claim,
    ) -> Result<(), Error> {
        self.0.reserve(claim.into())?;
        let result = claim.reserve(hooks);
        self.0.reserved(result.is_ok());
        result
    }
    pub(crate) fn defer(&mut self) {
        self.0.defer();
        debug_assert!(self.distinct_groups() <= 16);
    }
    pub(crate) fn distinct_groups(&self) -> usize {
        self.0.account(0, 0).groups
    }
    pub(crate) fn needs_flush(&self, additional_claims: usize, additional_groups: usize) -> bool {
        self.0.account(additional_claims, additional_groups).flush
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
        let account = self.0.account(0, 0);
        if account.accepted == account.count {
            return Ok(());
        }
        (hooks.rollback_allocations)()?;
        self.0.rollback()?;
        for i in 0..account.accepted {
            let c = self.0.replay(i);
            let claim = if c.inode {
                Claim::Inode(c.group, c.first)
            } else {
                Claim::Blocks(c.group, c.first, c.len)
            };
            claim.reserve(hooks)?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Runs(ffi::Ledger);
impl Runs {
    pub(crate) fn add_leaf(&mut self, data: &[u8]) -> Result<(), Error> {
        self.0.leaf(data)
    }
    pub(crate) fn validate(
        &self,
        hooks: &JournalExtentHooks,
        keep: Option<u64>,
    ) -> Result<(), Error> {
        if let Some(view) = self.0.runs() {
            let mut entries = [ExtentRun::default(); 16];
            for (dst, run) in entries.iter_mut().zip(view) {
                *dst = (run.logical, run.physical, run.len, run.unwritten);
            }
            (hooks.validate_extents)(&entries[..view.len()], keep)?;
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
