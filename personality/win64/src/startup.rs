use crate::derpl_ffi::pe_loader::safe::*;

pub const HANDLE_LIST: usize = 0x20002;
pub const JOB_LIST: usize = 0x2000d;
pub const MITIGATION: usize = 0x20007;
// PROCESS_CREATION_MITIGATION_POLICY2_CET_USER_SHADOW_STACKS_ALWAYS_OFF.
// The Win64 worker currently has no user shadow stack.
pub const CET_OFF: u64 = 2 << 28;
pub const CHILD_POLICY: usize = 0x2000e;
pub const COMPONENT_FILTER: usize = 0x2001a;

#[cfg(test)]
const INVALID: u32 = 87;
#[cfg(test)]
const UNSUPPORTED: u32 = 50;

#[repr(C, align(8))]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Attributes([u8; 64]);

impl Default for Attributes {
    fn default() -> Self {
        Self([0; 64])
    }
}

fn check(code: u32) -> Result<(), u32> {
    if code == 0 { Ok(()) } else { Err(code) }
}

impl Attributes {
    pub fn new(capacity: u32) -> Result<Self, u32> {
        let mut list = Self::default();
        check(wpe_attributes(&mut list.0, capacity))?;
        Ok(list)
    }

    pub fn update(&mut self, kind: usize, size: usize, value: [u64; 2]) -> Result<(), u32> {
        check(wpe_update(&mut self.0, kind, size, value[0], value[1]))
    }

    pub fn jobs(&self) -> Result<impl Iterator<Item = u64>, u32> {
        let list = *self;
        self.launch(true)?;
        Ok((0..).map_while(move |i| {
            let mut addr = 0;
            (wpe_job(&list.0, i, &mut addr) == 0).then_some(addr)
        }))
    }

    pub fn launch(&self, inherit: bool) -> Result<(Option<(u64, u32)>, bool), u32> {
        let (mut array, mut count, mut restricted) = (0, 0, false);
        check(wpe_launch(
            &self.0,
            inherit,
            &mut array,
            &mut count,
            &mut restricted,
        ))?;
        Ok(((count != 0).then_some((array, count)), restricted))
    }
}

#[test]
fn accepts_only_shadow_stack_policy_matching_the_worker() {
    let mut list = Attributes::new(1).unwrap();
    for word in [1 << 28, 3 << 28, CET_OFF | 1] {
        assert_eq!(list.update(MITIGATION, 16, [0, word]), Err(UNSUPPORTED));
    }
    assert_eq!(list.update(MITIGATION, 8, [0, CET_OFF]), Err(INVALID));
    list.update(MITIGATION, 16, [0, CET_OFF]).unwrap();
    assert_eq!(list.launch(false), Ok((None, false)));
    list.0[32] = 1; // Corrupt the first mitigation policy.
    assert_eq!(list.launch(false), Err(UNSUPPORTED));
}

#[test]
fn attributes_are_independent_bounded_and_revalidated() {
    let mut list = Attributes::new(3).unwrap();
    list.update(CHILD_POLICY, 4, [1, 0]).unwrap();
    list.update(COMPONENT_FILTER, 4, [1, 0]).unwrap();
    let before = list;
    assert_eq!(list.update(MITIGATION, 16, [0, 1]), Err(UNSUPPORTED));
    assert_eq!(list.update(CHILD_POLICY, 4, [0, 0]), Err(183));
    assert_eq!(
        list.update(HANDLE_LIST, 16, [u64::MAX - 4, 0]),
        Err(INVALID)
    );
    assert_eq!(list, before);
    list.update(HANDLE_LIST, 16, [0x10000, 0]).unwrap();
    assert_eq!(list.launch(false), Err(INVALID));
    assert_eq!(list.launch(true), Ok((Some((0x10000, 2)), true)));
    assert_eq!(list.update(MITIGATION, 8, [0; 2]), Err(INVALID));
    list.0[12..16].fill(0xff); // Corrupt the handle count.
    assert_eq!(list.launch(true), Err(INVALID));
    assert_eq!(Attributes::default().launch(true), Err(INVALID));
}

/// Values are indexed by the bit position of VER_* in dwTypeMask.
pub const VERSION: [u32; 8] = [0, 10, 19045, 2, 0, 0, 0, 1];
pub fn verify_version(requested: [u32; 8], types: u32, conditions: u64) -> Result<bool, u32> {
    let mut matches = false;
    check(wpe_verify(
        requested.map(u32::to_le_bytes).as_flattened(),
        types,
        conditions,
        &mut matches,
    ))?;
    Ok(matches)
}

#[test]
fn version_hierarchy_compares_build_independently_and_rejects_bad_conditions() {
    let mut wanted = VERSION;
    wanted[1] = 6;
    wanted[0] = 3;
    let ge = 3 | (3 << 3);
    assert_eq!(verify_version(wanted, 3, ge), Ok(true));
    wanted[2] += 1;
    assert_eq!(verify_version(wanted, 7, ge | (3 << 6)), Ok(false));
    wanted[1] = 10;
    assert_eq!(verify_version(wanted, 3, ge), Ok(false));
    assert_eq!(verify_version(VERSION, 3, 2 | (2 << 3)), Ok(false));
    assert_eq!(verify_version(VERSION, 3, ge), Ok(true));
    assert_eq!(verify_version(VERSION, 0x40, 6 << 18), Ok(true));
    assert_eq!(verify_version(VERSION, 0x40, 2 << 18), Err(87));
}

#[test]
fn job_list_is_separate_from_handle_inheritance() {
    let mut list = Attributes::new(1).unwrap();
    list.update(JOB_LIST, 16, [0x20000, 0]).unwrap();
    assert_eq!(list.launch(false), Ok((None, false)));
    assert!(list.jobs().unwrap().eq([0x20000, 0x20008]));
}
