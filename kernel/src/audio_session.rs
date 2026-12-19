use crate::derpl_bridge::audio_mixer;

/// Device-independent output level shared by input and PCM workers.
pub(crate) struct OutputVolume;
pub(crate) static OUTPUT_VOLUME: OutputVolume = OutputVolume::new();

#[derive(Clone, Copy)]
pub(crate) enum Adjustment {
    Louder,
    Quieter,
    ToggleMute,
}

impl OutputVolume {
    const fn new() -> Self {
        Self
    }

    pub(crate) fn setting(&self) -> (u8, bool) {
        let volume = audio_mixer::volume();
        (volume.level, volume.muted)
    }

    pub(crate) fn generation(&self) -> u32 {
        audio_mixer::volume_generation()
    }

    pub(crate) fn set_level(&self, percent: u8) -> bool {
        audio_mixer::volume_set_level(percent)
    }

    pub(crate) fn set_muted(&self, muted: bool) {
        audio_mixer::volume_set_muted(muted);
    }

    pub(crate) fn percent(&self) -> u8 {
        audio_mixer::volume_percent()
    }

    pub(crate) fn adjust(&self, change: Adjustment) {
        audio_mixer::volume_adjust(match change {
            Adjustment::Louder => audio_mixer::LOUDER,
            Adjustment::Quieter => audio_mixer::QUIETER,
            Adjustment::ToggleMute => audio_mixer::TOGGLE_MUTE,
        });
    }
}

pub(crate) fn worker_home() -> Option<usize> {
    usize::try_from(audio_mixer::worker_home(crate::smp_runtime::ready_mask())).ok()
}

/// Each device serializes submission. A busy device leaves the stage available for retry.
pub(crate) fn pump<const FRAMES: usize, E>(
    bus: usize,
    busy: E,
    fault: E,
    submit: impl FnOnce(&[i16]) -> Result<(), E>,
) -> Result<Option<audio_mixer::AmStageResult>, E> {
    let mut pcm = [[0; 2]; FRAMES];
    let stage = audio_mixer::stage_period(bus, OUTPUT_VOLUME.percent(), &mut pcm);
    match stage.status {
        audio_mixer::EMPTY => return Ok(None),
        audio_mixer::BUSY => return Err(busy),
        audio_mixer::OK if stage.frames == FRAMES => {}
        _ => return Err(fault),
    }
    submit(pcm.as_flattened())?;
    if audio_mixer::commit_period(bus, stage.receipt) != audio_mixer::OK {
        return Err(fault);
    }
    Ok(Some(stage))
}

#[cfg(test)]
static VOLUME_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn master_volume_restores_level_after_mute() {
    let _guard = VOLUME_TEST.lock().unwrap();
    audio_mixer::volume_reset();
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
    assert_eq!(volume.generation(), 4);
    audio_mixer::volume_reset();
}

#[test]
fn absolute_mixer_writes_preserve_mute_and_reject_invalid_levels() {
    let _guard = VOLUME_TEST.lock().unwrap();
    audio_mixer::volume_reset();
    let volume = OutputVolume::new();
    volume.set_muted(true);
    assert!(volume.set_level(41));
    assert_eq!(volume.setting(), (41, true));
    assert_eq!(volume.percent(), 0);
    assert!(!volume.set_level(101));
    assert_eq!(volume.generation(), 2);
    volume.set_muted(false);
    assert_eq!(volume.percent(), 41);
    audio_mixer::volume_reset();
}

#[test]
fn busy_period_retries_original_mix_and_credits_only_completed_frames() {
    use audio_mixer::*;
    const BUS: usize = 3;
    let _guard = VOLUME_TEST.lock().unwrap();
    volume_reset();
    assert_eq!(configure(BUS, 2, 4, 2), OK);
    let a = open_channel(BUS, 1);
    let b = open_channel(BUS, 2);
    assert_eq!(begin(BUS, 1, a), OK);
    assert_eq!(begin(BUS, 2, b), OK);
    assert_eq!(write_period(BUS, 1, a, &[[20, -20]; 2]), OK);
    assert_eq!(
        pump::<2, _>(BUS, BUSY, DEVICE, |pcm| {
            assert_eq!(pcm, [20, -20, 20, -20]);
            Err(BUSY)
        }),
        Err(BUSY)
    );
    let ticket = bus_stats(BUS).pending;
    assert_ne!(ticket, 0);
    assert_eq!(writable_frames(BUS, 1, a), 2);
    assert_eq!(write_period(BUS, 2, b, &[[30, -30]; 2]), OK);
    assert_eq!(set_channel_level(BUS, 1, a, 50, false), OK);
    let accepted = pump::<2, _>(BUS, BUSY, DEVICE, |pcm| {
        assert_eq!(pcm, [10, -10, 10, -10]);
        Ok(())
    })
    .unwrap()
    .unwrap();
    assert_eq!(accepted.receipt, ticket);
    assert_eq!(writable_frames(BUS, 1, a), 4);
    assert_eq!(clock(BUS, 1, a).completed, 0);
    assert_eq!(complete_period(BUS, ticket), OK);
    assert_eq!(clock(BUS, 1, a).completed, 2);
    assert_eq!(clock(BUS, 2, b).completed, 0);
    let next = pump::<2, _>(BUS, BUSY, DEVICE, |pcm| {
        assert_eq!(pcm, [30, -30, 30, -30]);
        Ok(())
    })
    .unwrap()
    .unwrap();
    assert_eq!(discard_period(BUS, next.receipt), OK);
    assert_eq!(clock(BUS, 2, b).completed, 0);
    assert_eq!(close_channel(BUS, 1, a), OK);
    assert_eq!(close_channel(BUS, 2, b), OK);
    assert_eq!(bus_stats(BUS).queued, 0);
}

#[cfg(not(test))]
pub(crate) mod linux {
    use super::audio_mixer;
    use crate::{native_hda::*, native_usb_audio::*, native_virtio_audio::*};
    use aluminos_linux::derpl_ffi::audio::{laud_mix_frames, laud_pending};

    struct Device {
        home: extern "C" fn() -> i32,
        open: extern "C" fn() -> u64,
        begin: extern "C" fn(u64) -> u32,
        clock: extern "C" fn(u64) -> crate::native_hda::Clock,
        end: extern "C" fn(u64) -> u32,
        close: extern "C" fn(u64) -> u32,
    }

    const OUTPUTS: [Device; 3] = [
        Device {
            home: aluminos_hda_v1_home,
            open: aluminos_hda_v1_open,
            begin: aluminos_hda_v1_begin,
            clock: aluminos_hda_v1_clock,
            end: aluminos_hda_v1_end,
            close: aluminos_hda_v1_close,
        },
        Device {
            home: aluminos_usb_audio_v1_home,
            open: aluminos_usb_audio_v1_open,
            begin: aluminos_usb_audio_v1_begin,
            clock: aluminos_usb_audio_v1_clock,
            end: aluminos_usb_audio_v1_end,
            close: aluminos_usb_audio_v1_close,
        },
        Device {
            home: aluminos_virtio_audio_v1_home,
            open: aluminos_virtio_audio_v1_open,
            begin: aluminos_virtio_audio_v1_begin,
            clock: aluminos_virtio_audio_v1_clock,
            end: aluminos_virtio_audio_v1_end,
            close: aluminos_virtio_audio_v1_close,
        },
    ];

    pub(crate) struct LinuxOutput {
        bus: usize,
        token: u64,
        owner: u64,
        pcm: [[i16; 2]; 1024],
        offset: usize,
        len: usize,
    }
    impl LinuxOutput {
        pub(crate) fn open(owner: u64) -> Option<Self> {
            for (bus, dev) in OUTPUTS.iter().enumerate() {
                if (dev.home)() < 0 {
                    continue;
                }
                let token = (dev.open)();
                if token == 0 {
                    continue;
                }
                if (dev.begin)(token) == audio_mixer::OK {
                    return Some(Self { bus, token, owner, pcm: [[0; 2]; 1024], offset: 0, len: 0 });
                }
                (dev.close)(token);
            }
            None
        }
        // The device clock services DMA. Keep the channel open through its final receipt.
        pub(crate) fn service(&mut self) -> Result<bool, ()> {
            let clock = (OUTPUTS[self.bus].clock)(self.token);
            let frames = clock.period_frames as usize;
            if clock.status != audio_mixer::OK || !(1..=self.pcm.len()).contains(&frames) {
                return Err(());
            }
            let channel = audio_mixer::clock(self.bus, self.owner, self.token);
            if channel.status != audio_mixer::OK {
                return Err(());
            }
            if self.offset == self.len {
                if !laud_pending() {
                    return Ok(channel.submitted != channel.completed);
                }
                if channel.writable_frames < frames
                    || channel.submitted.saturating_sub(channel.completed) >= 2 * frames as u64
                {
                    return Ok(true);
                }
                self.offset = 0;
                self.len = laud_mix_frames(self.pcm.as_flattened_mut(), frames as u32) as usize;
                crate::linux_runtime::audio_progress();
            }
            let result =
                audio_mixer::write_frames(self.bus, self.owner, self.token, &self.pcm[self.offset..self.len]);
            match result.status {
                audio_mixer::OK => self.offset += result.accepted,
                audio_mixer::BUSY => {}
                _ => return Err(()),
            }
            Ok(true)
        }
    }
    impl Drop for LinuxOutput {
        fn drop(&mut self) {
            let dev = &OUTPUTS[self.bus];
            (dev.end)(self.token);
            (dev.close)(self.token);
        }
    }
}
