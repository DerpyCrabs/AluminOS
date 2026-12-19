#![cfg(test)]

use aluminos_audio::{
    Completion, Error, QueuedPlayback,
    mixer::{output_frame, playback_bus},
};
use std::collections::VecDeque;

include!(env!("AM_BINDINGS"));

mod derpl_bridge {
    include!(env!("AM_BRIDGE"));
}

#[path = "../../../../kernel/src/audio_session.rs"]
mod audio_session;

mod smp_runtime {
    pub fn ready_mask() -> u64 {
        0x102
    }
}

#[derive(Default)]
struct Sink {
    busy: bool,
    samples: Vec<i16>,
}

impl QueuedPlayback for Sink {
    fn try_write_period(&mut self, pcm: &[i16]) -> Result<(), Error> {
        self.samples.clear();
        self.samples.extend_from_slice(pcm);
        if self.busy { Err(Error::Busy) } else { Ok(()) }
    }
    fn poll_period(&mut self) -> Result<Option<Completion>, Error> {
        Ok(None)
    }
}

fn compare<const N: usize, const F: usize>(bus: usize, depth: usize) {
    let mut reference = playback_bus::<8, N, F>();
    assert_eq!(am_configure(bus, 8, N, F), 0);
    let mut sink = Sink::default();
    let mut pcm = AmPcm {
        frames: [AmFrame::default(); 1024],
    };
    let mut frames = [[0i16; 2]; F];
    let mut seed = 0x169fd38fu32;
    let mut sample = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 16) as i16
    };
    let mut tokens = [0; 8];
    for (i, token) in tokens.iter_mut().enumerate() {
        let owner = i as u64 + 1;
        *token = reference.open(owner).unwrap();
        assert_eq!(am_open_channel(bus, owner), *token);
        reference.begin(owner, *token).unwrap();
        assert_eq!(am_begin(bus, owner, *token), 0);
    }
    let mut queue = VecDeque::new();
    for cycle in 0..96 {
        if queue.len() == depth {
            let (r, id) = queue.pop_front().unwrap();
            reference.complete(r);
            assert_eq!(am_complete_period(bus, id), 0);
        }
        let mut ticket = 0;
        for attempt in 0..3 {
            for (i, &token) in tokens.iter().enumerate() {
                let owner = i as u64 + 1;
                if attempt == 0 || (attempt == 2 && i == cycle % 8) {
                    let gain = ((cycle * 17 + 13 * i + attempt * 5) % 101) as u8;
                    let muted = (cycle + i) % 11 == 0;
                    reference.set_level(owner, token, gain, muted).unwrap();
                    assert_eq!(am_set_channel_level(bus, owner, token, gain, muted), 0);
                }
                if attempt == 2 || (attempt == 0 && (i + cycle) % 3 == 0) {
                    continue;
                }
                for (j, f) in frames.iter_mut().enumerate() {
                    *f = [sample(), sample()];
                    pcm.frames[j] = AmFrame {
                        left: f[0],
                        right: f[1],
                    };
                }
                let expected = reference.write(owner, token, &frames);
                let actual = am_write_period(bus, owner, token, &mut pcm, F);
                assert_eq!(
                    actual,
                    if expected == Err(Error::Busy) {
                        1
                    } else {
                        expected.unwrap();
                        0
                    }
                );
            }
            sink.busy = attempt != 2;
            let gain = [0, 17, 50, 93, 100, 255][(cycle + attempt / 2) % 6];
            let result = reference.pump(gain, &mut sink);
            let staged = am_stage_period(bus, gain, &mut pcm);
            assert_eq!(staged.status, 0);
            assert_eq!(staged.frames, F);
            if attempt == 0 {
                ticket = staged.receipt;
            }
            assert_eq!(staged.receipt, ticket);
            for (j, pair) in sink.samples.chunks_exact(2).enumerate() {
                let frame = pcm.frames[j];
                assert_eq!(
                    [frame.left, frame.right],
                    pair,
                    "bus {bus}, cycle {cycle}, attempt {attempt}, frame {j}"
                );
            }
            assert_eq!(
                staged.nonzero_samples,
                sink.samples.iter().filter(|&&s| s != 0).count()
            );
            if sink.busy {
                assert!(matches!(result, Err(Error::Busy)));
            } else {
                let r = result.unwrap().unwrap();
                assert_eq!(r.nonzero_samples(), staged.nonzero_samples);
                assert_eq!(am_commit_period(bus, ticket), 0);
                queue.push_back((r, ticket));
            }
            for (i, &token) in tokens.iter().enumerate() {
                let owner = i as u64 + 1;
                let c = am_clock(bus, owner, token);
                assert_eq!(c.status, 0);
                assert_eq!(
                    (c.playing, c.completed, c.submitted, c.writable),
                    reference.clock(owner, token).unwrap()
                );
            }
        }
        if cycle % 9 == 0 {
            let i = (cycle / 9) % 8;
            let owner = i as u64 + 1;
            reference.end(owner, tokens[i]).unwrap();
            assert_eq!(am_end(bus, owner, tokens[i]), 0);
            if cycle % 18 == 0 {
                reference.close(owner, tokens[i]).unwrap();
                assert_eq!(am_close_channel(bus, owner, tokens[i]), 0);
                tokens[i] = reference.open(owner).unwrap();
                assert_eq!(am_open_channel(bus, owner), tokens[i]);
            }
            reference.begin(owner, tokens[i]).unwrap();
            assert_eq!(am_begin(bus, owner, tokens[i]), 0);
        }
    }
    for (r, id) in queue {
        reference.complete(r);
        assert_eq!(am_complete_period(bus, id), 0);
    }
    for (i, &token) in tokens.iter().enumerate() {
        let owner = i as u64 + 1;
        assert_eq!(
            am_clock(bus, owner, token).completed,
            reference.clock(owner, token).unwrap().1
        );
        assert_eq!(am_close_channel(bus, owner, token), 0);
    }
    assert!(am_bus_stats(bus).idle);
}

#[test]
fn hda() {
    compare::<4096, 1024>(0, 4);
}

#[test]
fn virtio() {
    compare::<2048, 480>(1, 1);
}

#[test]
fn usb() {
    compare::<2048, 480>(2, 3);
}

#[test]
fn saturation() {
    for gain in 0..=255 {
        for left in [
            i32::MIN,
            -262144,
            -32769,
            -32768,
            -1,
            0,
            32767,
            32768,
            262136,
            i32::MAX,
        ] {
            let right = !left;
            let f = am_output_frame(left, right, gain);
            assert_eq!([f.left, f.right], output_frame([left, right], gain));
        }
    }
}

#[test]
fn volume() {
    use audio_session::{Adjustment::*, OUTPUT_VOLUME as v};
    struct RefVolume {
        level: u8,
        muted: bool,
        generation: u32,
    }
    impl RefVolume {
        fn new() -> Self {
            Self {
                level: 100,
                muted: false,
                generation: 0,
            }
        }
        fn set_muted(&mut self, muted: bool) {
            self.muted = muted;
            self.generation = self.generation.wrapping_add(1);
        }
        fn set_level(&mut self, percent: u8) -> bool {
            if percent > 100 {
                return false;
            }
            self.level = percent;
            self.generation = self.generation.wrapping_add(1);
            true
        }
        fn adjust(&mut self, code: u8) {
            match code {
                0 => {
                    self.level = (self.level + 5).min(100);
                    self.muted = false;
                }
                1 => {
                    self.level = self.level.saturating_sub(5);
                    self.muted = false;
                }
                _ => self.muted = !self.muted,
            }
            self.generation = self.generation.wrapping_add(1);
        }
        fn percent(&self) -> u8 {
            if self.muted { 0 } else { self.level }
        }
    }

    am_volume_reset();
    assert_eq!(
        am_worker_home(smp_runtime::ready_mask()),
        audio_session::worker_home().unwrap() as i32
    );
    let mut r = RefVolume::new();
    for level in 0..=255 {
        for muted in [false, true] {
            for code in 0..3u8 {
                r.set_muted(muted);
                assert!(am_volume_set_muted(muted));
                assert_eq!(am_volume_set_level(level), r.set_level(level));
                r.adjust(code);
                assert!(am_volume_adjust(code));
                let a = am_volume();
                assert_eq!((a.level, a.muted), (r.level, r.muted));
                assert_eq!(a.percent, r.percent());
                assert_eq!(a.generation, r.generation);
            }
        }
    }
    am_volume_reset();
    let mut s = RefVolume::new();
    let base_gen = v.generation();
    for level in [0u8, 17, 50, 100, 101, 255] {
        for muted in [false, true] {
            for (code, action) in [Louder, Quieter, ToggleMute].into_iter().enumerate() {
                s.set_muted(muted);
                v.set_muted(muted);
                assert_eq!(v.set_level(level), s.set_level(level));
                s.adjust(code as u8);
                v.adjust(action);
                assert_eq!(v.setting(), (s.level, s.muted));
                assert_eq!(v.percent(), s.percent());
                assert_eq!(v.generation().wrapping_sub(base_gen), s.generation);
            }
        }
    }
}
