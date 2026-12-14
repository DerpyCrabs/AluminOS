//! Token objects and discrete access decisions for the Win64 personality.
//! Process memory isolation belongs to the architecture backend.
use crate::{sid, window::SESSION_SID};
use alloc::{collections::BTreeMap, vec, vec::Vec};

const DENIED: u32 = 5;
const INVALID_HANDLE: u32 = 6;
const INVALID_ACL: u32 = 1336;
const INVALID_PARAMETER: u32 = 87;
pub const QUERY: u32 = 8;
pub const ASSIGN_PRIMARY: u32 = 1;
const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
pub const DUPLICATE: u32 = 2;
pub const ADJUST_DEFAULT: u32 = 128;
pub const ALL: u32 = 0xf01ff;
pub const FIRST: u64 = 0x3600_0004;
pub const END: u64 = 0x3700_0000;

pub fn ace(kind: u8, flags: u8, mask: u32, principal: &[u8]) -> Result<Vec<u8>, u32> {
    if !sid::valid(principal) {
        return Err(1337);
    }
    if !matches!(kind, 0 | 1 | 17) || flags & !0x1f != 0 {
        return Err(INVALID_PARAMETER);
    }
    if kind == 17 && (principal[..8] != [1, 1, 0, 0, 0, 0, 0, 16] || mask & !7 != 0) {
        return Err(INVALID_PARAMETER);
    }
    let mut result = vec![kind, flags];
    result.extend_from_slice(&((principal.len() + 8) as u16).to_le_bytes());
    result.extend_from_slice(&mask.to_le_bytes());
    result.extend_from_slice(principal);
    Ok(result)
}

fn records(mut bytes: &[u8], count: Option<u16>) -> Result<Vec<&[u8]>, u32> {
    let mut entries = Vec::new();
    while !bytes.is_empty() && count.is_none_or(|n| entries.len() < usize::from(n)) {
        let header = bytes.get(..4).ok_or(INVALID_ACL)?;
        let size = usize::from(u16::from_le_bytes([header[2], header[3]]));
        if size < 4 || size % 4 != 0 || size > bytes.len() {
            return Err(INVALID_ACL);
        }
        entries.push(&bytes[..size]);
        bytes = &bytes[size..];
    }
    if count.is_some_and(|n| usize::from(n) != entries.len()) {
        return Err(INVALID_ACL);
    }
    Ok(entries)
}

fn entries(acl: &[u8]) -> Result<Vec<&[u8]>, u32> {
    if acl.len() < 8
        || acl.len() % 4 != 0
        || !matches!(acl[0], 2..=4)
        || usize::from(u16::from_le_bytes([acl[2], acl[3]])) != acl.len()
    {
        return Err(INVALID_ACL);
    }
    records(&acl[8..], Some(u16::from_le_bytes([acl[4], acl[5]])))
}

pub fn insert_aces(acl: &mut [u8], revision: u32, index: u32, extra: &[u8]) -> Result<(), u32> {
    let current = entries(acl)?;
    if !matches!(revision, 2..=4) || revision < u32::from(acl[0]) {
        return Err(1306);
    }
    let additions = records(extra, None)?;
    if additions.is_empty() {
        return Err(INVALID_PARAMETER);
    }
    let index = current.len().min(index as usize);
    let at = 8 + current[..index].iter().map(|r| r.len()).sum::<usize>();
    let used = 8 + current.iter().map(|r| r.len()).sum::<usize>();
    if extra.len() > acl.len() - used {
        return Err(1344);
    }
    let count = (current.len() + additions.len()) as u16;
    acl.copy_within(at..used, at + extra.len());
    acl[at..at + extra.len()].copy_from_slice(extra);
    acl[4..6].copy_from_slice(&count.to_le_bytes());
    acl[0] = revision as u8;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    installed: bool,
    pub kind: u32,
    pub level: u32,
    pub integrity: u32,
    pub groups: Vec<Vec<u8>>,
    pub denied: Vec<Vec<u8>>,
    pub restricting: Vec<Vec<u8>>,
    pub restricted: bool,
    pub dacl: Vec<u8>,
}

impl Token {
    pub fn logon_sid(&self) -> &Vec<u8> {
        &self.groups[0]
    }

    pub fn session(luid: u64) -> Self {
        let mut logon = vec![1, 3, 0, 0, 0, 0, 0, 5, 5, 0, 0, 0];
        logon.extend_from_slice(&((luid >> 32) as u32).to_le_bytes());
        logon.extend_from_slice(&(luid as u32).to_le_bytes());
        let mut dacl = vec![0; 28];
        dacl[0] = 2;
        dacl[2] = 28;
        insert_aces(
            &mut dacl,
            2,
            0,
            &ace(0, 0, 0x10000000, &SESSION_SID).unwrap(),
        )
        .unwrap();
        Self {
            kind: 1,
            level: 2,
            installed: false,
            integrity: 0x2000,
            groups: core::iter::once(logon)
                .chain([1, 11, 27].into_iter().filter_map(sid::well_known))
                .collect(),
            denied: Vec::new(),
            restricting: Vec::new(),
            restricted: false,
            dacl,
        }
    }

    pub fn restrict(
        &self,
        flags: u32,
        disable: Vec<Vec<u8>>,
        restrict: Vec<Vec<u8>>,
    ) -> Result<Self, u32> {
        // The session has no privileges to delete. Unsupported policy flags
        // (sandbox inert, LUA and write-only restriction) are not approximated.
        if flags & !1 != 0 {
            return Err(50);
        }
        let mut token = self.clone();
        token.restricted = true;
        for id in disable {
            if (id == SESSION_SID || token.groups.contains(&id)) && !token.denied.contains(&id) {
                token.denied.push(id);
            }
        }
        if !restrict.is_empty() {
            if token.restricting.is_empty() {
                token.restricting = restrict;
            } else {
                token.restricting.retain(|id| restrict.contains(id));
                if token.restricting.is_empty() {
                    return Err(DENIED);
                }
            }
        }
        Ok(token)
    }

    pub fn member(&self, principal: &[u8]) -> bool {
        self.normal(principal, false)
            && (self.restricting.is_empty() || self.restricting.iter().any(|id| id == principal))
    }
    fn normal(&self, id: &[u8], deny: bool) -> bool {
        (id == SESSION_SID || self.groups.iter().any(|g| g == id))
            && (deny || !self.denied.iter().any(|g| g == id))
    }

    pub fn set_dacl(&mut self, acl: Vec<u8>) -> Result<(), u32> {
        entries(&acl)?;
        self.dacl = acl;
        Ok(())
    }

    pub fn lower_integrity(&mut self, rid: u32) -> Result<(), u32> {
        if rid > self.integrity {
            return Err(DENIED);
        }
        self.integrity = rid;
        Ok(())
    }

    pub fn check(&self, acl: &[u8], desired: u32, generic: [u32; 4]) -> Result<bool, u32> {
        if self.kind != 2 || self.level < 1 {
            return Err(1346);
        }
        if desired & 0x02000000 != 0 {
            return Err(50);
        }
        if desired & 0xf0000000 != 0 {
            return Err(1360);
        }
        Ok(self.allowed(acl, generic)? & desired == desired)
    }

    /// Access is decided once per bit, by the first matching ACE. Restricted
    /// tokens also need a grant from the restricting SID list.
    pub(crate) fn allowed(&self, acl: &[u8], generic: [u32; 4]) -> Result<u32, u32> {
        let aces = entries(acl)?;
        let pass = |restricted: bool| -> Result<u32, u32> {
            let mut decided = 0;
            let mut allowed = 0;
            for &a in &aces {
                if !matches!(a[0], 0 | 1) {
                    return Err(50);
                }
                if a.len() < 16 || !sid::valid(&a[8..]) {
                    return Err(INVALID_ACL);
                }
                if a[1] & 8 != 0 {
                    continue;
                }
                let id = &a[8..];
                let deny = a[0] == 1;
                let matches = if restricted {
                    self.restricting.iter().any(|g| g == id)
                } else {
                    self.normal(id, deny)
                };
                if !matches {
                    continue;
                }
                let mut mask = u32::from_le_bytes(a[4..8].try_into().unwrap());
                for (i, &bits) in generic.iter().enumerate() {
                    if mask & (0x80000000 >> i) != 0 {
                        mask |= bits;
                    }
                }
                if !deny {
                    allowed |= mask & !decided;
                }
                decided |= mask;
            }
            Ok(allowed & 0x0fff_ffff)
        };
        let normal = pass(false)?;
        if self.restricting.is_empty() {
            Ok(normal)
        } else {
            Ok(normal & pass(true)?)
        }
    }
}

// This is the token object's access policy. Token::dacl is instead the
// default ACL on *new* objects created by the holder.
struct TokenObject {
    owner: u32,
    token: Token,
}

fn grant_access(mask: u32, available: u32) -> Result<u32, u32> {
    if mask & !(available | MAXIMUM_ALLOWED) != 0 {
        return Err(DENIED);
    }
    Ok(if mask & MAXIMUM_ALLOWED != 0 {
        available
    } else {
        mask
    })
}

pub struct Tokens {
    next: u64,
    handles: BTreeMap<(u32, u64), (u32, u64)>,
    objects: BTreeMap<u64, TokenObject>,
}
impl Tokens {
    pub const fn new() -> Self {
        Self {
            next: FIRST,
            handles: BTreeMap::new(),
            objects: BTreeMap::new(),
        }
    }
    fn allocate(&mut self) -> Result<u64, u32> {
        if self.next >= END {
            return Err(8);
        }
        let id = self.next;
        self.next += 4;
        Ok(id)
    }
    // The executing process has a fixed identity. A handle to it cannot
    // change enforcement by mutating a detached token snapshot.
    pub fn open_process(&mut self, pid: u32, access: u32, mut token: Token) -> Result<u64, u32> {
        token.installed = true;
        self.insert(pid, access, token)
    }
    /// The caller already proved query access to the process object.
    /// A foreign installed identity can only be inspected in this session.
    pub fn query_process(
        &mut self,
        caller: u32,
        target: u32,
        access: u32,
        mut identity: Token,
    ) -> Result<u64, u32> {
        if target == caller {
            return self.open_process(caller, access, identity);
        }
        let grant = grant_access(access, QUERY)?;
        identity.installed = true;
        self.insert_owned(caller, target, grant, identity)
    }

    pub fn insert(&mut self, pid: u32, access: u32, token: Token) -> Result<u64, u32> {
        self.insert_owned(pid, pid, access, token)
    }
    fn insert_owned(
        &mut self,
        pid: u32,
        owner: u32,
        access: u32,
        token: Token,
    ) -> Result<u64, u32> {
        let access = grant_access(access, ALL)?;
        let handle = self.allocate()?;
        self.objects.insert(handle, TokenObject { owner, token });
        self.handles.insert((pid, handle), (access, handle));
        Ok(handle)
    }
    fn resolve(&self, pid: u32, h: u64, desired: u32) -> Result<(u32, u64), u32> {
        let &(grant, id) = self.handles.get(&(pid, h)).ok_or(INVALID_HANDLE)?;
        if desired & !grant != 0 {
            return Err(DENIED);
        }
        Ok((grant, id))
    }
    pub fn object_id(&self, pid: u32, h: u64) -> Result<u64, u32> {
        self.resolve(pid, h, 0).map(|(_, id)| id)
    }
    pub fn get(&self, pid: u32, h: u64, desired: u32) -> Result<&Token, u32> {
        let (_, id) = self.resolve(pid, h, desired)?;
        self.objects
            .get(&id)
            .map(|object| &object.token)
            .ok_or(INVALID_HANDLE)
    }
    pub fn adjust(&mut self, pid: u32, h: u64) -> Result<&mut Token, u32> {
        let (_, id) = self.resolve(pid, h, ADJUST_DEFAULT)?;
        let token = &mut self.objects.get_mut(&id).ok_or(INVALID_HANDLE)?.token;
        if token.installed {
            return Err(50);
        }
        Ok(token)
    }
    pub fn duplicate(&mut self, pid: u32, h: u64, dst: u32, mask: Option<u32>) -> Result<u64, u32> {
        let (grant, id) = self.resolve(pid, h, mask.unwrap_or(0))?;
        let copy = self.allocate()?;
        self.handles
            .insert((dst, copy), (mask.unwrap_or(grant), id));
        Ok(copy)
    }
    pub fn derive(
        &mut self,
        pid: u32,
        h: u64,
        access: u32,
        make: impl FnOnce(&Token) -> Result<Token, u32>,
    ) -> Result<u64, u32> {
        let (grant, id) = self.resolve(pid, h, DUPLICATE)?;
        let object = self.objects.get(&id).ok_or(INVALID_HANDLE)?;
        // Only the owner can request additional access on the object.
        let available = if object.owner == pid { ALL } else { grant };
        let access = if access == 0 {
            grant
        } else {
            grant_access(access, available)?
        };
        let mut token = make(&object.token)?;
        token.installed = false;
        self.insert_owned(pid, object.owner, access, token)
    }
    pub fn primary(&self, pid: u32, h: u64) -> Result<&Token, u32> {
        let token = self.get(pid, h, QUERY | DUPLICATE | ASSIGN_PRIMARY)?;
        if token.kind != 1 {
            return Err(1349);
        }
        Ok(token)
    }
    pub fn same_identity(token: &Token, mut current: Token) -> bool {
        // Installation is a property of the object, not its identity.
        current.installed = token.installed;
        current == *token
    }
    pub fn close(&mut self, pid: u32, h: u64) -> bool {
        let Some((_, id)) = self.handles.remove(&(pid, h)) else {
            return false;
        };
        if !self.handles.values().any(|&(_, other)| other == id) {
            self.objects.remove(&id);
        }
        true
    }
    pub fn retire(&mut self, pid: u32) {
        self.handles.retain(|&(owner, _), _| owner != pid);
        self.objects
            .retain(|id, _| self.handles.values().any(|(_, other)| other == id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn foreign_primary_is_read_only_and_preserves_its_restrictions() {
        let mut table = Tokens::new();
        let other = Token::session(41).restrict(1, vec![], vec![]).unwrap();
        assert_eq!(
            table.query_process(1, 2, DUPLICATE, other.clone()),
            Err(DENIED)
        );
        let h = table.query_process(1, 2, QUERY, other).unwrap();
        assert!(table.get(1, h, QUERY).unwrap().restricted);
        assert!(table.get(2, h, QUERY).is_err());
        assert_eq!(table.duplicate(1, h, 1, Some(ADJUST_DEFAULT)), Err(DENIED));
        assert_eq!(table.derive(1, h, QUERY, |t| Ok(t.clone())), Err(DENIED));
        table.retire(2);
        assert!(table.get(1, h, QUERY).unwrap().restricted);
    }

    #[test]
    fn primary_token_requires_explicit_rights_and_matching_identity() {
        let mut tokens = Tokens::new();
        let token = Token::session(7);
        let h = tokens.open_process(12, DUPLICATE, token.clone()).unwrap();
        let copy = |t: &Token| Ok(t.clone());
        let query = tokens.derive(12, h, QUERY, copy).unwrap();
        assert_eq!(tokens.primary(12, query), Err(DENIED));
        assert_eq!(tokens.derive(12, query, 0, copy), Err(DENIED));
        let same = tokens.derive(12, h, 0, copy).unwrap();
        assert_eq!(tokens.get(12, same, QUERY), Err(DENIED));
        assert_eq!(tokens.duplicate(12, h, 12, Some(QUERY)), Err(DENIED));
        let alias = tokens.duplicate(12, h, 99, None).unwrap();
        assert_eq!(tokens.derive(99, alias, QUERY, copy), Err(DENIED));
        let local_copy = tokens.derive(99, alias, 0, copy).unwrap();
        assert_eq!(tokens.derive(99, local_copy, QUERY, copy), Err(DENIED));
        let primary = tokens.derive(12, h, MAXIMUM_ALLOWED, copy).unwrap();
        assert!(Tokens::same_identity(
            tokens.primary(12, primary).unwrap(),
            token.clone()
        ));
        let impersonation = tokens
            .derive(12, primary, 0, |t| {
                let mut t = t.clone();
                t.kind = 2;
                Ok(t)
            })
            .unwrap();
        assert_eq!(tokens.primary(12, impersonation), Err(1349));
        let restricted = tokens
            .derive(12, primary, 0, |t| t.restrict(1, vec![], vec![]))
            .unwrap();
        assert!(!Tokens::same_identity(
            tokens.primary(12, restricted).unwrap(),
            token.clone()
        ));
        tokens
            .adjust(12, primary)
            .unwrap()
            .lower_integrity(4096)
            .unwrap();
        assert!(!Tokens::same_identity(
            tokens.primary(12, primary).unwrap(),
            token
        ));
    }
    #[test]
    fn primary_token_aliases_reject_mutation_but_derived_objects_are_independent() {
        let mut tokens = Tokens::new();
        let process = tokens.open_process(12, ALL, Token::session(7)).unwrap();
        let alias = tokens.duplicate(12, process, 12, None).unwrap();
        assert_eq!(tokens.adjust(12, alias).unwrap_err(), 50);
        let copy = tokens.derive(12, process, 0, |t| Ok(t.clone())).unwrap();
        tokens
            .adjust(12, copy)
            .unwrap()
            .lower_integrity(0x1000)
            .unwrap();
        assert_eq!(tokens.get(12, process, QUERY).unwrap().integrity, 0x2000);
    }
    #[test]
    fn restricted_check_requires_both_passes_and_preserves_deny_only_groups() {
        let mut original = Token::session(1);
        original.kind = 2;
        let world = sid::well_known(1).unwrap();
        let other = sid::well_known(18).unwrap();
        let token = original
            .restrict(1, vec![world.clone()], vec![other.clone()])
            .unwrap();
        let mut acl = vec![0; 88];
        acl[0] = 2;
        acl[2] = 88;
        let append = |acl: &mut [u8], id: &[u8]| {
            insert_aces(acl, 2, u32::MAX, &ace(0, 0, 1, id).unwrap()).unwrap()
        };
        append(&mut acl, &world);
        append(&mut acl, &other);
        assert!(original.check(&acl, 1, [0; 4]).unwrap());
        assert!(!token.check(&acl, 1, [0; 4]).unwrap());
        append(&mut acl, &SESSION_SID);
        assert!(token.check(&acl, 1, [0; 4]).unwrap());
        insert_aces(&mut acl, 2, 0, &ace(1, 0, 1, &world).unwrap()).unwrap();
        assert!(!token.check(&acl, 1, [0; 4]).unwrap());
        assert!(token.restrict(0, vec![], vec![world]).is_err());
    }
    #[test]
    fn aliases_share_updates_derived_tokens_are_independent_and_access_is_checked() {
        let mut tokens = Tokens::new();
        let h = tokens.insert(1, ALL, Token::session(1)).unwrap();
        let alias = tokens.duplicate(1, h, 2, Some(QUERY)).unwrap();
        let restricted = tokens
            .derive(1, h, 0, |t| t.restrict(1, vec![], vec![]))
            .unwrap();
        assert_eq!(tokens.object_id(1, h), tokens.object_id(2, alias));
        assert_ne!(tokens.object_id(1, h), tokens.object_id(1, restricted));
        assert!(tokens.adjust(2, alias).is_err());
        assert!(tokens.get(1, alias, QUERY).is_err());
        assert!(tokens.duplicate(2, alias, 1, Some(ALL)).is_err());
        tokens.adjust(1, h).unwrap().lower_integrity(4096).unwrap();
        assert_eq!(tokens.get(2, alias, QUERY).unwrap().integrity, 4096);
        assert_eq!(tokens.get(1, restricted, QUERY).unwrap().integrity, 8192);
        assert!(tokens.adjust(1, h).unwrap().lower_integrity(8192).is_err());
        tokens.retire(1);
        assert!(tokens.get(2, alias, QUERY).is_ok());
        assert!(tokens.close(2, alias));
        assert!(tokens.objects.is_empty());
    }
    #[test]
    fn malformed_or_oversized_additions_leave_acl_unchanged() {
        let mut acl = Token::session(1).dacl;
        let before = acl.clone();
        assert_eq!(insert_aces(&mut acl, 2, 0, &[0; 4]), Err(INVALID_ACL));
        assert_eq!(
            insert_aces(&mut acl, 2, 0, &ace(0, 0, 2, &SESSION_SID).unwrap()),
            Err(1344)
        );
        assert_eq!(acl, before);
    }
}

/// Merge explicit SID-based entries. Audit policies, named accounts and
/// inheritance propagation require other object providers and are rejected.
pub fn merge_acl(old: Option<&[u8]>, changes: &[(u32, u32, u8, Vec<u8>)]) -> Result<Vec<u8>, u32> {
    let mut revision = 2;
    let mut records = Vec::<Vec<u8>>::new();
    if let Some(acl) = old {
        for entry in entries(acl)? {
            if !matches!(entry[0], 0 | 1) || entry.len() < 16 || !sid::valid(&entry[8..]) {
                return Err(50);
            }
            records.push(entry.to_vec());
        }
        revision = acl[0];
    }
    for (mode, mask, flags, principal) in changes {
        if !sid::valid(principal) {
            return Err(1337);
        }
        let same = |e: &Vec<u8>| e[1] & 16 == 0 && &e[8..] == principal;
        match mode {
            1 => {}
            2 | 4 => records.retain(|entry| !same(entry)),
            3 => {}
            _ => return Err(50),
        }
        if *mode == 4 {
            continue;
        }
        let kind = u8::from(*mode == 3);
        if *flags & !15 != 0 {
            return Err(87);
        }
        if let Some(entry) = records
            .iter_mut()
            .find(|e| same(e) && e[0] == kind && e[1] == *flags)
        {
            let prev = u32::from_le_bytes(entry[4..8].try_into().unwrap());
            entry[4..8].copy_from_slice(&(prev | mask).to_le_bytes());
        } else {
            let entry = ace(kind, *flags, *mask, principal)?;
            let index = if kind == 1 {
                0
            } else {
                records
                    .iter()
                    .position(|e| e[0] == 0 || e[1] & 16 != 0)
                    .unwrap_or(records.len())
            };
            records.insert(index, entry);
        }
    }
    let size =
        u16::try_from(8 + records.iter().map(Vec::len).sum::<usize>()).map_err(|_| 1344u32)?;
    let mut bytes = vec![revision, 0];
    bytes.extend_from_slice(&size.to_le_bytes());
    bytes.extend_from_slice(&(records.len() as u16).to_le_bytes());
    bytes.extend_from_slice(&[0, 0]);
    for record in records {
        bytes.extend_from_slice(&record);
    }
    Ok(bytes)
}

#[test]
fn explicit_acl_merge_orders_denials_combines_grants_and_revokes_only_the_target() {
    let owner = SESSION_SID.to_vec();
    let world = sid::well_known(1).unwrap();
    let mut token = Token::session(7);
    token.kind = 2;
    let acl = merge_acl(
        None,
        &[
            (1, 1, 0, owner.clone()),
            (1, 2, 0, owner.clone()),
            (3, 2, 0, world.clone()),
        ],
    )
    .unwrap();
    assert_eq!(entries(&acl).unwrap().len(), 2);
    assert_eq!(acl[8], 1);
    assert!(token.check(&acl, 1, [0; 4]).unwrap());
    assert!(!token.check(&acl, 2, [0; 4]).unwrap());
    let acl = merge_acl(Some(&acl), &[(4, 0, 0, world)]).unwrap();
    assert!(token.check(&acl, 3, [0; 4]).unwrap());
    let acl = merge_acl(Some(&acl), &[(2, 4, 0, owner)]).unwrap();
    assert!(!token.check(&acl, 3, [0; 4]).unwrap());
    assert!(token.check(&acl, 4, [0; 4]).unwrap());
}

#[test]
fn logon_group_is_stable_across_derivation_and_unique_per_session() {
    let token = Token::session(0x0000_0002_0000_0003);
    let id = token.logon_sid();
    assert_eq!(sid::numeric(id).as_deref(), Some("S-1-5-5-2-3"));
    assert!(token.member(id));
    let limited = token.restrict(1, vec![id.to_vec()], vec![]).unwrap();
    assert_eq!(limited.logon_sid(), id);
    assert!(!limited.member(id));
    assert_ne!(Token::session(4).logon_sid(), id);
}

/// SECURITY_DESCRIPTOR_RELATIVE, with offsets in owner/group/SACL/DACL order.
pub fn relative_descriptor(parts: [Option<&[u8]>; 4]) -> Vec<u8> {
    let mut bytes = vec![0; 20];
    bytes[0] = 1;
    bytes[3] = 0x80;
    for (i, part) in parts.into_iter().enumerate() {
        if let Some(part) = part {
            let offset = bytes.len() as u32;
            bytes[4 + i * 4..8 + i * 4].copy_from_slice(&offset.to_le_bytes());
            bytes[2] |= [0, 0, 16, 4][i];
            bytes.extend_from_slice(part);
        }
    }
    bytes
}

fn sddl_bits(mut text: &str, names: &[(&str, u32)]) -> Result<u32, u32> {
    if let Some(hex) = text.strip_prefix("0x") {
        return u32::from_str_radix(hex, 16).map_err(|_| 1338u32);
    }
    let mut bits = 0;
    while !text.is_empty() {
        let (name, value) = names
            .iter()
            .find(|(name, _)| text.starts_with(name))
            .ok_or(1338u32)?;
        bits |= value;
        text = &text[name.len()..];
    }
    Ok(bits)
}

/// Explicit SID ACEs for pipe and file descriptors. Never silently drop
/// unsupported SDDL sections or turn a malformed DACL into a null DACL.
pub fn parse_descriptor(mut text: &str) -> Result<Vec<u8>, u32> {
    let mut parts: [Option<Vec<u8>>; 4] = Default::default();
    let mut control = 0u8;
    text = text.trim();
    if text.is_empty() || !text.is_ascii() {
        return Err(1338);
    }
    while !text.is_empty() {
        let index = match text.get(..2) {
            Some("O:") => 0,
            Some("G:") => 1,
            Some("S:") => 2,
            Some("D:") => 3,
            _ => return Err(1338),
        };
        if parts[index].is_some() {
            return Err(1338);
        }
        text = &text[2..];
        if index < 2 {
            let end = text.find(':').map_or(text.len(), |i| i.saturating_sub(1));
            parts[index] = Some(sid::parse(text[..end].trim()).ok_or(1337u32)?);
            text = &text[end..];
            continue;
        }
        if let Some(rest) = text.strip_prefix('P') {
            control |= if index == 2 { 0x20 } else { 0x10 };
            text = rest;
        }
        let mut acl = vec![2, 0, 0, 0, 0, 0, 0, 0];
        let mut count = 0u16;
        while let Some(rest) = text.strip_prefix('(') {
            let (body, tail) = rest.split_once(')').ok_or(1338u32)?;
            text = tail.trim_start();
            let mut fields = body.split(';');
            let kind = match (index, fields.next()) {
                (2, Some("ML")) => 17,
                (3, Some("A")) => 0,
                (3, Some("D")) => 1,
                _ => return Err(1338),
            };
            let flags = sddl_bits(
                fields.next().ok_or(1338u32)?,
                &[("OI", 1), ("CI", 2), ("NP", 4), ("IO", 8), ("ID", 16)],
            )?;
            let rights = fields.next().ok_or(1338u32)?;
            let mask = if kind == 17 {
                sddl_bits(rights, &[("NW", 1), ("NR", 2), ("NX", 4)])?
            } else {
                sddl_bits(
                    rights,
                    &[
                        ("GA", 0x10000000),
                        ("GR", 0x80000000),
                        ("GW", 0x40000000),
                        ("GX", 0x20000000),
                        ("FA", 0x1f01ff),
                        ("FR", 0x120089),
                        ("FW", 0x120116),
                        ("FX", 0x1200a0),
                    ],
                )?
            };
            if fields.next() != Some("") || fields.next() != Some("") {
                return Err(1338);
            }
            let principal = sid::parse(fields.next().ok_or(1338u32)?).ok_or(1337u32)?;
            if fields.next().is_some() {
                return Err(1338);
            }
            acl.extend(ace(
                kind,
                u8::try_from(flags).map_err(|_| 1338u32)?,
                mask,
                &principal,
            )?);
            if acl.len() > u16::MAX as usize {
                return Err(1344);
            }
            count += 1;
        }
        let size = acl.len() as u16;
        acl[2..4].copy_from_slice(&size.to_le_bytes());
        acl[4..6].copy_from_slice(&count.to_le_bytes());
        parts[index] = Some(acl);
    }
    let mut result = relative_descriptor(parts.each_ref().map(Option::as_deref));
    result[3] |= control;
    Ok(result)
}

#[test]
fn low_integrity_pipe_descriptor_preserves_both_acls() {
    let sd = parse_descriptor("O:SYG:BUD:P(A;;GRGW;;;WD)S:(ML;;NW;;;LW)").unwrap();
    assert_eq!(&sd[..4], &[1, 0, 20, 0x90]);
    assert_eq!(&sd[20..32], sid::parse("SY").unwrap());
    let sacl = u32::from_le_bytes(sd[12..16].try_into().unwrap()) as usize;
    let dacl = u32::from_le_bytes(sd[16..20].try_into().unwrap()) as usize;
    assert_eq!(
        entries(&sd[sacl..dacl]).unwrap()[0],
        ace(17, 0, 1, &sid::well_known(66).unwrap()).unwrap()
    );
    assert_eq!(
        entries(&sd[dacl..]).unwrap()[0],
        ace(0, 0, 0xc0000000, &sid::parse("WD").unwrap()).unwrap()
    );
    for bad in [
        "S:(ML;;NW;;;WD)",
        "S:(ML;;GA;;;LW)",
        "D:(A;;GA;;;WD)D:",
        "S:(ML;;NW;;;LW",
        "D:(A;;GA;;;WD)junk",
    ] {
        assert!(parse_descriptor(bad).is_err());
    }
}

/// Apply inheritable access entries to a newly observed child object.
pub fn inherit_dacl(parent: &[u8], directory: bool) -> Result<Option<Vec<u8>>, u32> {
    let mut child = vec![parent.first().copied().unwrap_or(0), 0, 0, 0, 0, 0, 0, 0];
    let mut count = 0u16;
    for entry in entries(parent)? {
        let flags = entry[1];
        let inherited = if directory && flags & 2 != 0 {
            if flags & 4 != 0 { 0 } else { flags & 3 }
        } else if directory && flags & 5 == 1 {
            9 // OI | IO: propagate through the directory to files only.
        } else if !directory && flags & 1 != 0 {
            0
        } else {
            continue;
        };
        let start = child.len();
        child.extend_from_slice(entry);
        child[start + 1] = inherited | 16;
        count += 1;
    }
    let len = child.len() as u16;
    child[2..4].copy_from_slice(&len.to_le_bytes());
    child[4..6].copy_from_slice(&count.to_le_bytes());
    Ok((count != 0).then_some(child))
}

#[test]
fn cache_grants_propagate_to_files_and_respect_no_propagate() {
    let package = sid::parse("AC").unwrap();
    let acl = merge_acl(None, &[(1, 1, 1, package.clone()), (1, 2, 7, package)]).unwrap();
    let dir = inherit_dacl(&acl, true).unwrap().unwrap();
    let flags: Vec<_> = entries(&dir).unwrap().iter().map(|e| e[1]).collect();
    assert_eq!(flags, [16, 25]);
    let file = inherit_dacl(&dir, false).unwrap().unwrap();
    assert_eq!(entries(&file).unwrap().len(), 1);
    assert_eq!(
        &file[8..],
        ace(0, 16, 1, &sid::parse("AC").unwrap()).unwrap()
    );
}

pub const LABEL: u32 = 0x10;
pub const PROTECTED_DACL: u32 = 0x8000_0000;
pub const UNPROTECTED_DACL: u32 = 0x2000_0000;

pub fn validate_fields(ty: u32, fields: u32, set: bool) -> Result<(), u32> {
    if !matches!(ty, 1 | 6) || fields & !(7 | LABEL | PROTECTED_DACL | UNPROTECTED_DACL) != 0 {
        return Err(50);
    }
    let protection = fields & (PROTECTED_DACL | UNPROTECTED_DACL);
    if fields == 0 || (protection != 0 && (!set || fields & 4 == 0 || protection.count_ones() != 1))
    {
        return Err(INVALID_PARAMETER);
    }
    Ok(())
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct ObjectSecurity {
    owner: Option<Vec<u8>>,
    group: Option<Vec<u8>>,
    label: Option<Vec<u8>>,
    pub dacl: Option<Vec<u8>>,
    protected: bool,
}

impl ObjectSecurity {
    // Validate the entire update before changing any part of the descriptor.
    pub fn update(&mut self, ty: u32, fields: u32, parts: [Option<Vec<u8>>; 4]) -> Result<(), u32> {
        validate_fields(ty, fields, true)?;
        for (part, bit) in parts.iter().zip([1, 2, LABEL, 4]) {
            if part.is_some() != (fields & bit != 0) {
                return Err(INVALID_PARAMETER);
            }
        }
        let [owner, group, label, dacl] = parts;
        for id in [&owner, &group].into_iter().flatten() {
            if !sid::valid(id) {
                return Err(1337);
            }
        }
        if let Some(acl) = &label {
            let records = entries(acl)?;
            let [entry] = records.as_slice() else {
                return Err(INVALID_ACL);
            };
            if entry.len() != 20 || entry[0] != 17 {
                return Err(INVALID_ACL);
            }
            ace(
                17,
                entry[1],
                u32::from_le_bytes(entry[4..8].try_into().unwrap()),
                &entry[8..],
            )?;
        }
        if let Some(acl) = dacl {
            self.dacl = Some(merge_acl(Some(&acl), &[])?);
            if fields & (PROTECTED_DACL | UNPROTECTED_DACL) != 0 {
                self.protected = fields & PROTECTED_DACL != 0;
            }
        }
        if owner.is_some() {
            self.owner = owner;
        }
        if group.is_some() {
            self.group = group;
        }
        if label.is_some() {
            self.label = label;
        }
        Ok(())
    }

    pub fn descriptor(&self, ty: u32, fields: u32, inherited: &[u8]) -> Result<Vec<u8>, u32> {
        validate_fields(ty, fields, false)?;
        let group = sid::well_known(27).ok_or(1337u32)?;
        let medium = if fields & LABEL != 0 && self.label.is_none() {
            parse_descriptor("S:(ML;;NW;;;ME)")?
        } else {
            Vec::new()
        };
        let mut bytes = relative_descriptor([
            (fields & 1 != 0).then_some(self.owner.as_deref().unwrap_or(&SESSION_SID)),
            (fields & 2 != 0).then_some(self.group.as_deref().unwrap_or(&group)),
            (fields & LABEL != 0).then(|| self.label.as_deref().unwrap_or_else(|| &medium[20..])),
            (fields & 4 != 0).then_some(self.dacl.as_deref().unwrap_or(inherited)),
        ]);
        if self.protected && fields & 4 != 0 {
            bytes[3] |= 0x10;
        }
        Ok(bytes)
    }
}

#[test]
fn kernel_and_file_labels_round_trip_without_replacing_protected_dacl() {
    for ty in [1, 6] {
        let mut object = ObjectSecurity::default();
        let low = parse_descriptor("S:(ML;;NW;;;LW)").unwrap();
        assert_eq!(
            object.descriptor(ty, LABEL, &[]).unwrap(),
            parse_descriptor("S:(ML;;NW;;;ME)").unwrap()
        );
        let acl = parse_descriptor("D:(A;;GR;;;WD)").unwrap()[20..].to_vec();
        object
            .update(
                ty,
                PROTECTED_DACL | 7,
                [sid::parse("SY"), sid::parse("BU"), None, Some(acl.clone())],
            )
            .unwrap();
        object
            .update(ty, LABEL, [None, None, Some(low[20..].to_vec()), None])
            .unwrap();
        assert_eq!(object.descriptor(ty, LABEL, &[]).unwrap(), low);
        assert_eq!(
            object.descriptor(ty, LABEL | 7, &[]).unwrap(),
            parse_descriptor("O:SYG:BUS:(ML;;NW;;;LW)D:P(A;;GR;;;WD)").unwrap()
        );
        let before = object.clone();
        assert!(
            object
                .update(
                    ty,
                    LABEL | 4,
                    [None, None, Some(acl.clone()), Some(acl.clone())]
                )
                .is_err()
        );
        assert_eq!(object, before);
        object
            .update(ty, UNPROTECTED_DACL | 4, [None, None, None, Some(acl)])
            .unwrap();
        assert_eq!(object.descriptor(ty, 4, &[]).unwrap()[3], 0x80);
        assert_eq!(
            validate_fields(ty, PROTECTED_DACL | UNPROTECTED_DACL | 4, true),
            Err(87)
        );
    }
}
