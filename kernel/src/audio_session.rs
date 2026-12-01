/// Device-independent output level. Keep mute and the saved level in one
/// atomic word so that input and PCM workers never need a shared lock.
pub(crate) struct OutputVolume(core::sync::atomic::AtomicU8);
pub(crate) static OUTPUT_VOLUME: OutputVolume = OutputVolume::new();
#[derive(Clone, Copy)]
pub(crate) enum Adjustment { Louder, Quieter, ToggleMute }

impl OutputVolume {
    const MUTED: u8 = 128;
    const fn new() -> Self { Self(core::sync::atomic::AtomicU8::new(100)) }

    pub(crate) fn percent(&self) -> u8 {
        let setting = self.0.load(core::sync::atomic::Ordering::Relaxed);
        if setting & Self::MUTED != 0 { 0 } else { setting }
    }

    pub(crate) fn adjust(&self, change: Adjustment) {
        use core::sync::atomic::Ordering::Relaxed;
        let _ = self.0.try_update(Relaxed, Relaxed, |state| {
            let level = state & !Self::MUTED;
            Some(match change {
                Adjustment::Louder => (level + 5).min(100),
                Adjustment::Quieter => level.saturating_sub(5),
                Adjustment::ToggleMute => state ^ Self::MUTED,
            })
        });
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

pub(crate) fn worker_home() -> Option<usize> {
    let online = crate::smp_runtime::ready_mask();
    (online != 0).then(|| (u64::BITS - online.leading_zeros() - 1) as usize)
}
