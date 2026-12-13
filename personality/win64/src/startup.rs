//! Processor-independent decisions for Win64 process startup.
pub const HANDLE_LIST: usize = 0x20002;
pub const JOB_LIST: usize = 0x2000d;
pub const MITIGATION: usize = 0x20007;
// PROCESS_CREATION_MITIGATION_POLICY2_CET_USER_SHADOW_STACKS_ALWAYS_OFF.
// The Win64 worker currently has no user shadow stack.
pub const CET_OFF: u64 = 2 << 28;
pub const CHILD_POLICY: usize = 0x2000e;
pub const COMPONENT_FILTER: usize = 0x2001a;
const MAGIC: u32 = u32::from_le_bytes(*b"ATTR");
const INVALID: u32 = 87;
const UNSUPPORTED: u32 = 50;

/// Opaque, caller-owned PROC_THREAD_ATTRIBUTE_LIST. Only integers are
/// stored in guest memory. Validate all fields again at process creation.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Attributes {
    signature: u32,
    capacity: u32,
    present: u32,
    count: u32,
    array: u64,
    child_policy: u32,
    components: u32,
    mitigation: [u64; 2],
    job_array: u64,
    job_count: u64,
}

impl Attributes {
    pub fn new(capacity: u32) -> Result<Self, u32> {
        if !(1..=64).contains(&capacity) {
            return Err(INVALID);
        }
        Ok(Self {
            signature: MAGIC,
            capacity,
            ..Self::default()
        })
    }
    fn validate(&self) -> Result<(), u32> {
        if self.signature != MAGIC
            || !(1..=64).contains(&self.capacity)
            || self.present.count_ones() > self.capacity
            || self.present & !31 != 0
        {
            return Err(INVALID);
        }
        if self.present & 1 != 0 {
            if self.count == 0
                || self.count > 65536
                || self.array < 0x10000
                || self.array.checked_add(u64::from(self.count) * 8).is_none()
            {
                return Err(INVALID);
            }
        } else if self.count != 0 || self.array != 0 {
            return Err(INVALID);
        }
        if self.present & 16 != 0 {
            if !(1..=64).contains(&self.job_count)
                || self.job_array < 0x10000
                || self.job_array.checked_add(self.job_count * 8).is_none()
            {
                return Err(INVALID);
            }
        } else if self.job_array != 0 || self.job_count != 0 {
            return Err(INVALID);
        }
        // This runtime has no Kernel Transaction Manager. Its only supported
        // component exclusion is COMPONENT_KTM. Unknown filters fail closed.
        if self.components & !1 != 0
            || self.child_policy & !1 != 0
            || !matches!(self.mitigation, [0, 0 | CET_OFF])
        {
            return Err(UNSUPPORTED);
        }
        Ok(())
    }

    pub fn update(&mut self, kind: usize, size: usize, value: [u64; 2]) -> Result<(), u32> {
        self.validate()?;
        let mut next = *self;
        let bit = match kind {
            HANDLE_LIST if size % 8 == 0 && size <= 65536 * 8 => {
                next.array = value[0];
                next.count = (size / 8) as u32;
                1
            }
            JOB_LIST if size % 8 == 0 && size <= 64 * 8 => {
                next.job_array = value[0];
                next.job_count = (size / 8) as u64;
                16
            }
            CHILD_POLICY if size == 4 => {
                next.child_policy = value[0].try_into().map_err(|_| INVALID)?;
                2
            }
            COMPONENT_FILTER if size == 4 => {
                next.components = value[0].try_into().map_err(|_| INVALID)?;
                4
            }
            MITIGATION if matches!(size, 4 | 8 | 16) => {
                if (size < 16 && value[1] != 0) || (size == 4 && value[0] > u32::MAX.into()) {
                    return Err(INVALID);
                }
                next.mitigation = value;
                8
            }
            HANDLE_LIST | JOB_LIST | CHILD_POLICY | COMPONENT_FILTER | MITIGATION => {
                return Err(INVALID);
            }
            _ => return Err(UNSUPPORTED),
        };
        if next.present & bit != 0 {
            return Err(183);
        }
        next.present |= bit;
        next.validate()?;
        *self = next;
        Ok(())
    }

    pub fn jobs(&self) -> Result<impl Iterator<Item = u64>, u32> {
        self.validate()?;
        let base = self.job_array;
        Ok((0..self.job_count).map(move |i| base + i * 8))
    }
    pub fn launch(&self, inherit: bool) -> Result<(Option<(u64, u32)>, bool), u32> {
        self.validate()?;
        if self.count != 0 && !inherit {
            return Err(INVALID);
        }
        Ok((
            (self.count != 0).then_some((self.array, self.count)),
            self.child_policy == 1,
        ))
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
    list.mitigation[0] = 1;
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
    list.count = u32::MAX;
    assert_eq!(list.launch(true), Err(INVALID));
    assert_eq!(Attributes::default().launch(true), Err(INVALID));
}

/// Values are indexed by the bit position of VER_* in dwTypeMask.
pub const VERSION: [u32; 8] = [0, 10, 19045, 2, 0, 0, 0, 1];
pub fn verify_version(requested: [u32; 8], types: u32, conditions: u64) -> Result<bool, u32> {
    if types == 0 || types & !0xff != 0 {
        return Err(INVALID);
    }
    let op = |i: usize| (conditions >> (3 * i)) & 7;
    let active = |i: usize| types & (1u32 << i) != 0;
    for i in 0..8 {
        if active(i) && !(if i == 6 { 6..=7 } else { 1..=5 }).contains(&op(i)) {
            return Err(INVALID);
        }
    }
    let test = |i: usize, c: u64| {
        let (a, b) = (VERSION[i], requested[i]);
        match c {
            1 => a == b,
            2 => a > b,
            3 => a >= b,
            4 => a < b,
            5 => a <= b,
            6 => a & b == b,
            7 => b == 0 || a & b != 0,
            _ => false,
        }
    };
    for i in [2, 3, 6, 7] {
        if active(i) && !test(i, op(i)) {
            return Ok(false);
        }
    }
    let mut ordered = [1, 0, 5, 4].into_iter().filter(|&i| active(i));
    if let Some(first) = ordered.next() {
        let mut condition = op(first);
        for i in core::iter::once(first).chain(ordered) {
            if condition == 1 {
                condition = op(i);
            }
            if VERSION[i] != requested[i] {
                return Ok(test(i, condition));
            }
        }
        return Ok(matches!(condition, 1 | 3 | 5));
    }
    Ok(true)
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
