//! Address index with fixed heap metadata allocated once at construction.
//! Later operations allocate nothing; numeric ranges are not ownership authority.
//! AVL links follow kernel/memory/src/frames.rs. Slots never move during rotations
//! or removal: outstanding pin tokens continue to identify the same owner.
#![forbid(unsafe_code)]
extern crate alloc;
use alloc::{boxed::Box, vec::Vec};
use crate::native::{Error, Result};
type Index = u32;
const NONE: Index = u32::MAX;
#[derive(Clone, Copy)]
struct Entry { start: usize, end: usize, left: Index, right: Index, height: u8 }
impl Entry { const EMPTY: Self = Self { start: 0, end: 0, left: NONE, right: NONE, height: 0 }; }
pub(crate) struct RangeIndex<const N: usize> {
    entries: Box<[Entry]>, root: Index, unused: Index, admitted: usize, len: usize,
}
impl<const N: usize> RangeIndex<N> {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::try_new().expect("range-index metadata allocation")
    }
    pub fn try_new() -> Result<Self> {
        if N >= NONE as usize { return Err(Error::Exhausted); }
        let mut entries = Vec::new();
        entries.try_reserve_exact(N).map_err(|_| Error::Exhausted)?;
        entries.resize_with(N, || Entry::EMPTY);
        Ok(Self { entries: entries.into_boxed_slice(), root: NONE, unused: NONE, admitted: 0, len: 0 })
    }
    pub fn len(&self) -> usize { self.len }
    pub fn vacant(&self) -> Result<usize> {
        if self.unused != NONE { Ok(self.unused as usize) }
        else if self.admitted < N { Ok(self.admitted) }
        else { Err(Error::Exhausted) }
    }
    /// Inspect before publication: failure leaves both capacity and tree intact.
    pub fn insert(&mut self, start: usize, bytes: usize) -> Result<usize> {
        let end = start.checked_add(bytes).ok_or(Error::Overflow)?;
        if bytes == 0 || self.overlap(start, end).is_some() { return Err(Error::Invalid); }
        let i = self.vacant()?;
        if self.unused != NONE { self.unused = self.entries[i].left; }
        else { self.admitted += 1; }
        self.entries[i] = Entry { start, end, ..Entry::EMPTY };
        self.root = self.insert_tree(self.root, i as Index);
        self.len += 1;
        Ok(i)
    }
    pub fn remove(&mut self, i: usize) {
        assert!(i < self.admitted && self.entries[i].height != 0);
        self.root = self.remove_tree(self.root, i as Index);
        self.entries[i] = Entry { left: self.unused, ..Entry::EMPTY };
        self.unused = i as Index;
        self.len -= 1;
    }
    pub fn exact(&self, start: usize) -> Option<usize> {
        let mut i = self.root;
        while i != NONE {
            let n = self.node(i);
            if start == n.start { return Some(i as usize); }
            i = if start < n.start { n.left } else { n.right };
        }
        None
    }
    /// First intersecting owner by address. Disjoint live ranges make both
    /// bounds monotonic; crossing a gap into an owner is also detected.
    /// Preserve the existing empty-range rule: an interior point intersects.
    pub fn overlap(&self, start: usize, end: usize) -> Option<usize> {
        let mut i = self.root;
        let mut candidate = NONE;
        while i != NONE {
            let n = self.node(i);
            if n.end > start { candidate = i; i = n.left; }
            else { i = n.right; }
        }
        if candidate != NONE && self.node(candidate).start < end { Some(candidate as usize) }
        else { None }
    }
    fn node(&self, i: Index) -> Entry { self.entries[i as usize] }
    fn height(&self, i: Index) -> u8 { if i == NONE { 0 } else { self.node(i).height } }
    fn refresh(&mut self, i: Index) {
        let n = self.node(i);
        self.entries[i as usize].height = 1 + self.height(n.left).max(self.height(n.right));
    }
    fn rotate_left(&mut self, i: Index) -> Index {
        let r = self.node(i).right;
        self.entries[i as usize].right = self.node(r).left;
        self.entries[r as usize].left = i;
        self.refresh(i);
        self.refresh(r);
        r
    }
    fn rotate_right(&mut self, i: Index) -> Index {
        let l = self.node(i).left;
        self.entries[i as usize].left = self.node(l).right;
        self.entries[l as usize].right = i;
        self.refresh(i);
        self.refresh(l);
        l
    }
    fn balance(&mut self, i: Index) -> Index {
        self.refresh(i);
        let n = self.node(i);
        let delta = i16::from(self.height(n.left)) - i16::from(self.height(n.right));
        if delta > 1 {
            let l = self.node(n.left);
            if self.height(l.left) < self.height(l.right) {
                let root = self.rotate_left(n.left);
                self.entries[i as usize].left = root;
            }
            self.rotate_right(i)
        } else if delta < -1 {
            let r = self.node(n.right);
            if self.height(r.right) < self.height(r.left) {
                let root = self.rotate_right(n.right);
                self.entries[i as usize].right = root;
            }
            self.rotate_left(i)
        } else {
            i
        }
    }
    fn insert_tree(&mut self, root: Index, i: Index) -> Index {
        if root == NONE {
            self.entries[i as usize].left = NONE;
            self.entries[i as usize].right = NONE;
            self.refresh(i);
            return i;
        }
        if self.node(i).start < self.node(root).start {
            let child = self.insert_tree(self.node(root).left, i);
            self.entries[root as usize].left = child;
        } else {
            let child = self.insert_tree(self.node(root).right, i);
            self.entries[root as usize].right = child;
        }
        self.balance(root)
    }
    // Extract links, never copy payloads: partition and lease identities stay stable.
    fn extract_min(&mut self, root: Index) -> (Index, Index) {
        let n = self.node(root);
        if n.left == NONE {
            return (n.right, root);
        }
        let (left, minimum) = self.extract_min(n.left);
        self.entries[root as usize].left = left;
        (self.balance(root), minimum)
    }
    fn remove_tree(&mut self, root: Index, i: Index) -> Index {
        let n = self.node(root);
        if root == i {
            if n.right == NONE {
                return n.left;
            }
            let (right, replacement) = self.extract_min(n.right);
            self.entries[replacement as usize].left = n.left;
            self.entries[replacement as usize].right = right;
            return self.balance(replacement);
        }
        if self.node(i).start < n.start {
            let child = self.remove_tree(n.left, i);
            self.entries[root as usize].left = child;
        } else {
            let child = self.remove_tree(n.right, i);
            self.entries[root as usize].right = child;
        }
        self.balance(root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn validate<const N:usize>(tree:&RangeIndex<N>,root:Index,lo:usize,hi:usize)->(u8,usize) {
        if root==NONE{return (0,0);}
        let n=tree.node(root);assert!(n.start>=lo && n.end<=hi && n.start<n.end);
        let (l,lc)=validate(tree,n.left,lo,n.start);
        let (r,rc)=validate(tree,n.right,n.end,hi);
        assert!((i16::from(l)-i16::from(r)).abs()<=1);
        assert_eq!(n.height,1+l.max(r));(n.height,lc+rc+1)
    }
    #[test]
    fn randomized_stable_slots_and_interval_queries() {
        let mut t=RangeIndex::<128>::new();let mut model=[None;128];let mut random=17u64;
        for _ in 0..20000 {
            random^=random<<13;random^=random>>7;random^=random<<17;
            let key=random as usize%128;let base=4096+key*8192;
            if let Some(slot)=model[key] {t.remove(slot);model[key]=None;}
            else {model[key]=Some(t.insert(base,4096).unwrap());}
            assert_eq!(validate(&t,t.root,0,usize::MAX).1,t.len());
            for (k,expected) in model.iter().enumerate() {
                let address=4096+k*8192;
                assert_eq!(t.exact(address),*expected);
                assert_eq!(t.overlap(address+1,address+2),*expected);
                assert_eq!(t.overlap(address+4096,address+8192),None);
                assert_eq!(t.overlap(address-1,address+1),*expected);
            }
        }
    }
    #[test]
    fn capacity_and_failure_are_atomic() {
        let mut empty=RangeIndex::<0>::new();assert_eq!(empty.insert(4096,1),Err(Error::Exhausted));
        let mut t=RangeIndex::<2>::new();let a=t.insert(4096,4096).unwrap();
        for (base,size) in [(4096,1),(8191,2),(1,8192),(1,0)] {assert_eq!(t.insert(base,size),Err(Error::Invalid));}
        assert_eq!(t.insert(usize::MAX,1),Err(Error::Overflow));assert_eq!(t.len(),1);
        let b=t.insert(8192,4096).unwrap();assert_eq!(t.insert(16384,1),Err(Error::Exhausted));
        assert_eq!(t.overlap(8191,8193),Some(a));
        t.remove(a);assert_eq!(t.exact(8192),Some(b));assert_eq!(t.insert(1,1),Ok(a));
    }
}
