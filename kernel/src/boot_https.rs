//! Owned boot inputs for the authenticated host HTTPS fixture. Parsing proves
//! format only; the caller must authenticate the closed launch/firmware chain.
//! The DER is validated by TLS, not by this byte copier. No entropy lives here.
const ROOT_LIMIT:usize=16_384;
const LAST_UNIX_SECOND:u64=253_402_300_799;
#[derive(Debug,PartialEq,Eq)]
pub enum Error { Time,Root,Nonce }
pub struct Config {
    unix_seconds:u64,
    root:[u8;ROOT_LIMIT],
    root_len:usize,
    nonce:[u8;32],
}
impl Config {
    pub(crate) fn parse(time:&[u8],root:&[u8],nonce:&[u8])->Result<Self,Error> {
        let unix_seconds=u64::from_le_bytes(time.try_into().map_err(|_|Error::Time)?);
        if !(1..=LAST_UNIX_SECOND).contains(&unix_seconds) {return Err(Error::Time)}
        if root.is_empty() || root.len()>ROOT_LIMIT {return Err(Error::Root)}
        let nonce:[u8;32]=nonce.try_into().map_err(|_|Error::Nonce)?;
        if !nonce.iter().all(|b|b.is_ascii_digit() || (b'a'..=b'f').contains(b)) {return Err(Error::Nonce)}
        let mut copied=[0;ROOT_LIMIT];
        copied[..root.len()].copy_from_slice(root);
        Ok(Self{unix_seconds,root:copied,root_len:root.len(),nonce})
    }
    pub fn root_der(&self)->&[u8] {&self.root[..self.root_len]}
    pub fn nonce(&self)->&str {core::str::from_utf8(&self.nonce).expect("validated ASCII nonce")}
    /// `elapsed_ns` is the platform monotonic interval since the caller's boot
    /// time anchor, never an arbitrary absolute hardware counter value.
    pub fn unix_seconds(&self,elapsed_ns:u64)->Result<u64,Error> {
        let now=self.unix_seconds.checked_add(elapsed_ns/1_000_000_000).ok_or(Error::Time)?;
        if now>LAST_UNIX_SECOND {return Err(Error::Time)}
        Ok(now)
    }
}
