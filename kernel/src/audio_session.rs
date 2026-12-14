/// Device-independent output level. Keep mute and the saved level in one
/// atomic word so that input and PCM workers never need a shared lock.
pub(crate) struct OutputVolume(core::sync::atomic::AtomicU8, core::sync::atomic::AtomicU32);
pub(crate) static OUTPUT_VOLUME: OutputVolume = OutputVolume::new();
#[derive(Clone, Copy)]
pub(crate) enum Adjustment { Louder, Quieter, ToggleMute }

impl OutputVolume {
    const MUTED: u8 = 128;
    const fn new() -> Self {
        Self(
            core::sync::atomic::AtomicU8::new(100),
            core::sync::atomic::AtomicU32::new(0),
        )
    }

    pub(crate) fn setting(&self) -> (u8, bool) {
        let state = self.0.load(core::sync::atomic::Ordering::Relaxed);
        (state & !Self::MUTED, state & Self::MUTED != 0)
    }

    pub(crate) fn generation(&self) -> u32 {
        self.1.load(core::sync::atomic::Ordering::Acquire)
    }

    pub(crate) fn set_level(&self, percent: u8) -> bool {
        if percent > 100 { return false; }
        use core::sync::atomic::Ordering::{AcqRel, Relaxed};
        let _ = self.0.try_update(Relaxed, Relaxed, |state| Some((state & Self::MUTED) | percent));
        self.1.fetch_add(1, AcqRel);
        true
    }

    pub(crate) fn set_muted(&self, muted: bool) {
        use core::sync::atomic::Ordering::{AcqRel, Relaxed};
        if muted { self.0.fetch_or(Self::MUTED, Relaxed); }
        else { self.0.fetch_and(!Self::MUTED, Relaxed); }
        self.1.fetch_add(1, AcqRel);
    }

    pub(crate) fn percent(&self) -> u8 {
        let (level, muted) = self.setting();
        if muted { 0 } else { level }
    }

    pub(crate) fn adjust(&self, change: Adjustment) {
        use core::sync::atomic::Ordering::{AcqRel, Relaxed};
        let _ = self.0.try_update(Relaxed, Relaxed, |state| {
            let level = state & !Self::MUTED;
            Some(match change {
                Adjustment::Louder => (level + 5).min(100),
                Adjustment::Quieter => level.saturating_sub(5),
                Adjustment::ToggleMute => state ^ Self::MUTED,
            })
        });
        self.1.fetch_add(1, AcqRel);
    }
}
#[cfg(test)]
#[test]
fn master_volume_restores_level_after_mute() {
    let volume = OutputVolume::new();
    assert_eq!(volume.percent(), 100);
    volume.adjust(Adjustment::Quieter);
    assert_eq!(volume.percent(), 95);
    volume.adjust(Adjustment::ToggleMute);
    assert_eq!(volume.percent(), 0);
    volume.adjust(Adjustment::ToggleMute);
    assert_eq!(volume.percent(), 95);
    volume.adjust(Adjustment::Louder);
    assert_eq!(volume.percent(), 100);
}

#[cfg(test)]
#[test]
fn absolute_mixer_writes_preserve_mute_and_reject_invalid_levels() {
    let volume = OutputVolume::new();
    volume.set_muted(true);
    assert!(volume.set_level(41));
    assert_eq!(volume.setting(), (41, true));
    assert_eq!(volume.percent(), 0);
    assert!(!volume.set_level(101));
    volume.set_muted(false);
    assert_eq!(volume.percent(), 41);
}

pub(crate) fn worker_home() -> Option<usize> {
    let online = crate::smp_runtime::ready_mask();
    (online != 0).then(|| (u64::BITS - online.leading_zeros() - 1) as usize)
}
