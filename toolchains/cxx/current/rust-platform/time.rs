// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::time::Duration;

#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct Instant(Duration);

#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct SystemTime(i128);

pub const UNIX_EPOCH: SystemTime = SystemTime(0);

impl Instant {
    pub fn now() -> Instant {
        Instant(clock(1))
    }

    pub fn checked_sub_instant(&self, other: &Instant) -> Option<Duration> {
        self.0.checked_sub(other.0)
    }

    pub fn checked_add_duration(&self, other: &Duration) -> Option<Instant> {
        Some(Instant(self.0.checked_add(*other)?))
    }

    pub fn checked_sub_duration(&self, other: &Duration) -> Option<Instant> {
        Some(Instant(self.0.checked_sub(*other)?))
    }
}

impl SystemTime {
    pub const MAX: Self = Self(i64::MAX as i128 * 1_000_000_000 + 999_999_999);
    pub const MIN: Self = Self(i64::MIN as i128 * 1_000_000_000);
    pub fn now() -> Self {
        let (seconds, nanos) = read_clock(0);
        Self(i128::from(seconds) * 1_000_000_000 + i128::from(nanos))
    }
    pub fn sub_time(&self, other: &Self) -> Result<Duration,Duration> {
        let delta=self.0-other.0;
        let nanos=delta.unsigned_abs();
        let duration=Duration::new((nanos/1_000_000_000) as u64,(nanos%1_000_000_000) as u32);
        if delta>=0 { Ok(duration) } else { Err(duration) }
    }
    pub fn checked_add_duration(&self, duration: &Duration) -> Option<Self> {
        let value=self.0+duration.as_nanos() as i128;
        (value<=Self::MAX.0).then_some(Self(value))
    }
    pub fn checked_sub_duration(&self, duration: &Duration) -> Option<Self> {
        let value=self.0-duration.as_nanos() as i128;
        (value>=Self::MIN.0).then_some(Self(value))
    }
}

unsafe extern "C" { fn aluminos_libc_v1_ClockGet(clock: i32, seconds: *mut i64, nanos: *mut i64) -> i32; }
fn read_clock(id: i32) -> (i64,i64) {
    let mut seconds=0; let mut nanos=0;
    let status=unsafe { aluminos_libc_v1_ClockGet(id, &mut seconds, &mut nanos) };
    assert_eq!(status, 0, "AluminOS clock read failed");
    assert!((0..1_000_000_000).contains(&nanos));
    (seconds,nanos)
}

fn clock(id: i32) -> Duration {
    let (seconds,nanos)=read_clock(id);
    assert!(seconds>=0, "negative monotonic time");
    Duration::new(seconds as u64,nanos as u32)
}
