//! Single-producer stereo streams for the 48 kHz output worker.
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

pub struct Stream<const N: usize> {
    frames: [AtomicU32; N],
    read: AtomicUsize,
    write: AtomicUsize,
}

pub struct Producer<'a, const N: usize>(&'a Stream<N>);
pub struct Consumer<'a, const N: usize>(&'a Stream<N>);

impl<const N: usize> Stream<N> {
    pub const fn new() -> Self {
        assert!(N.is_power_of_two());
        Self {
            frames: [const { AtomicU32::new(0) }; N],
            read: AtomicUsize::new(0),
            write: AtomicUsize::new(0),
        }
    }

    pub fn split(&mut self) -> (Producer<'_, N>, Consumer<'_, N>) {
        (Producer(self), Consumer(self))
    }
}

impl<const N: usize> Producer<'_, N> {
    pub fn writable_frames(&self) -> usize {
        let q = self.0;
        N - q.write.load(Ordering::Relaxed).wrapping_sub(q.read.load(Ordering::Acquire))
    }

    /// Returns the number of frames accepted. The caller retains the suffix.
    pub fn write(&mut self, frames: &[[i16; 2]]) -> usize {
        let q = self.0;
        let start = q.write.load(Ordering::Relaxed);
        let count = frames.len().min(self.writable_frames());
        for (index, &[left, right]) in frames[..count].iter().enumerate() {
            let frame = u32::from(left as u16) | (u32::from(right as u16) << 16);
            q.frames[start.wrapping_add(index) & (N - 1)].store(frame, Ordering::Relaxed);
        }
        q.write.store(start.wrapping_add(count), Ordering::Release);
        count
    }
}

impl<const N: usize> Consumer<'_, N> {
    /// Mix a snapshot without releasing its frames. Release the returned count
    /// after the output driver accepts the period. A busy device can therefore
    /// retry exactly the same samples while producers fill remaining space.
    fn stage(&self, period: &mut [[i32; 2]], gain: u8, muted: bool) -> usize {
        let q = self.0;
        let start = q.read.load(Ordering::Relaxed);
        let count = period.len().min(q.write.load(Ordering::Acquire).wrapping_sub(start));
        let gain = if muted { 0 } else { i32::from(gain.min(100)) };
        for (index, target) in period[..count].iter_mut().enumerate() {
            let frame = q.frames[start.wrapping_add(index) & (N - 1)].load(Ordering::Relaxed);
            target[0] += i32::from(frame as i16) * gain / 100;
            target[1] += i32::from((frame >> 16) as i16) * gain / 100;
        }
        count
    }

    fn release(&mut self, count: usize) {
        let q = self.0;
        let next = q.read.load(Ordering::Relaxed).wrapping_add(count);
        q.read.store(next, Ordering::Release);
    }
}

pub fn output_frame(frame: [i32; 2], master_gain: u8) -> [i16; 2] {
    frame.map(|sample| {
        let scaled = i64::from(sample) * i64::from(master_gain.min(100)) / 100;
        scaled.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
    })
}

pub struct Input<'a, const N: usize> {
    pub stream: Consumer<'a, N>,
    pub gain: u8,
    pub muted: bool,
}

/// Owned by the output worker. Holding the staged period across Busy also
/// prevents a newly arrived stream changing samples on a retry.
pub struct Mixer<'a, const INPUTS: usize, const N: usize, const FRAMES: usize> {
    inputs: [Input<'a, N>; INPUTS],
    pending: Option<[usize; INPUTS]>,
    rendered_gain: Option<u8>,
    output: [[i16; 2]; FRAMES],
}

impl<'a, const INPUTS: usize, const N: usize, const FRAMES: usize> Mixer<'a, INPUTS, N, FRAMES> {
    pub fn new(inputs: [Input<'a, N>; INPUTS]) -> Self {
        assert!(INPUTS <= (i32::MAX as usize / 32768));
        assert!(FRAMES > 0);
        Self { inputs, pending: None, rendered_gain: None, output: [[0; 2]; FRAMES] }
    }

    pub fn set_level(&mut self, channel: usize, gain: u8, muted: bool) -> bool {
        let Some(input) = self.inputs.get_mut(channel) else { return false };
        if input.gain != gain.min(100) || input.muted != muted { self.rendered_gain = None; }
        input.gain = gain.min(100);
        input.muted = muted;
        true
    }

    /// Called after the corresponding producer has stopped. A staged but
    /// unsubmitted period can be remixed because all inputs still own it.
    pub fn discard_input(&mut self, channel: usize) {
        let input = &mut self.inputs[channel];
        let q = input.stream.0;
        q.read.store(q.write.load(Ordering::Acquire), Ordering::Release);
        self.pending = None;
    }

    pub fn pump(&mut self, master_gain: u8, device: &mut impl crate::QueuedPlayback)
        -> Result<Option<[usize; INPUTS]>, crate::Error>
    {
        if self.pending.is_none() || self.rendered_gain != Some(master_gain) {
            let mut period = [[0; 2]; FRAMES];
            let counts = core::array::from_fn(|i| {
                let input = &self.inputs[i];
                // Keep the accepted source span stable across retries while
                // allowing a volume change to affect unsubmitted frames.
                let count = self.pending.map_or(FRAMES, |counts| counts[i]);
                input.stream.stage(&mut period[..count], input.gain, input.muted)
            });
            if counts.iter().all(|count| *count == 0) { return Ok(None); }
            for (output, frame) in self.output.iter_mut().zip(period) {
                *output = output_frame(frame, master_gain);
            }
            self.pending = Some(counts);
            self.rendered_gain = Some(master_gain);
        }
        device.try_write_period(self.output.as_flattened())?;
        let counts = self.pending.take().unwrap();
        for (input, count) in self.inputs.iter_mut().zip(counts) {
            input.stream.release(count);
        }
        Ok(Some(counts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_wrap_independently_and_clip_after_master_gain() {
        let mut a = Stream::<2>::new();
        let mut b = Stream::<2>::new();
        let (mut music, left) = a.split();
        let (mut effect, right) = b.split();
        let mut mixer = Mixer::<2, 2, 2>::new([
            Input { stream: left, gain: 100, muted: false },
            Input { stream: right, gain: 50, muted: false },
        ]);
        struct Sink { busy: bool, period: [i16; 4] }
        impl crate::QueuedPlayback for Sink {
            fn try_write_period(&mut self, samples: &[i16]) -> Result<(), crate::Error> {
                if self.busy { return Err(crate::Error::Busy); }
                self.period.copy_from_slice(samples);
                Ok(())
            }
            fn poll_period(&mut self) -> Result<Option<crate::Completion>, crate::Error> { Ok(None) }
        }
        let mut sink = Sink { busy: false, period: [0; 4] };
        for _ in 0..3 {
            assert_eq!(music.write(&[[30000, -30000]; 3]), 2);
            assert_eq!(effect.write(&[[20000, -20000]]), 1);
            sink.busy = true;
            assert_eq!(mixer.pump(50, &mut sink), Err(crate::Error::Busy));
            assert_eq!(music.write(&[[1, 1]]), 0);
            assert_eq!(effect.write(&[[100, -100]]), 1);
            sink.busy = false;
            assert_eq!(mixer.pump(100, &mut sink), Ok(Some([2, 1])));
            assert_eq!(sink.period, [32767, -32768, 30000, -30000]);
            sink.busy = true;
            assert_eq!(mixer.pump(100, &mut sink), Err(crate::Error::Busy));
            assert!(mixer.set_level(1, 50, true));
            sink.busy = false;
            assert_eq!(mixer.pump(100, &mut sink), Ok(Some([0, 1])));
            assert_eq!(sink.period, [0; 4]);
            assert!(mixer.set_level(1, 50, false));
            assert_eq!(mixer.pump(100, &mut sink), Ok(None));
        }
        assert_eq!(output_frame([40000, -40000], 100), [32767, -32768]);
    }
}

/// Client clocks count source frames only. Silence padding, other sources,
/// and receipts left in the device by an earlier lease do not advance them.
#[derive(Clone, Copy, Default)]
struct Client {
    owner: u64,
    token: u64,
    playing: bool,
    epoch: u64,
    submitted: u64,
    completed: u64,
}

pub struct PlaybackBus<'a, const INPUTS: usize, const N: usize, const FRAMES: usize> {
    mixer: Mixer<'a, INPUTS, N, FRAMES>,
    writers: [Producer<'a, N>; INPUTS],
    clients: [Client; INPUTS],
    next_token: u64,
}

#[derive(Clone, Copy)]
pub struct PeriodReceipt<const INPUTS: usize> {
    contributions: [(u64, u64, usize); INPUTS],
    nonzero_samples: usize,
}

impl<const INPUTS: usize> PeriodReceipt<INPUTS> {
    pub fn nonzero_samples(&self) -> usize { self.nonzero_samples }
}

impl<'a, const INPUTS: usize, const N: usize, const FRAMES: usize> PlaybackBus<'a, INPUTS, N, FRAMES> {
    pub fn next_token(&self) -> u64 { self.next_token }

    pub fn new(streams: &'a mut [Stream<N>; INPUTS]) -> Self {
        assert!(FRAMES <= N);
        let mut pairs = streams.each_mut().map(|stream| {
            let (writer, reader) = stream.split();
            (Some(writer), Some(reader))
        });
        Self {
            writers: core::array::from_fn(|i| pairs[i].0.take().unwrap()),
            mixer: Mixer::new(core::array::from_fn(|i| Input {
                stream: pairs[i].1.take().unwrap(), gain: 100, muted: false,
            })),
            clients: [Client::default(); INPUTS],
            next_token: 1,
        }
    }

    pub fn open(&mut self, owner: u64) -> Option<u64> {
        if owner == 0 { return None; }
        let slot = self.clients.iter().position(|c| c.token == 0)?;
        let token = self.next_token;
        self.next_token = token.checked_add(1)?;
        self.clients[slot] = Client { owner, token, ..Default::default() };
        self.mixer.set_level(slot, 100, false);
        Some(token)
    }

    fn slot(&self, owner: u64, token: u64) -> Result<usize, crate::Error> {
        self.clients.iter().position(|c| token != 0 && c.token == token && c.owner == owner)
            .ok_or(crate::Error::Device)
    }

    pub fn begin(&mut self, owner: u64, token: u64) -> Result<(), crate::Error> {
        let i = self.slot(owner, token)?;
        let client = &mut self.clients[i];
        if !client.playing {
            client.epoch = client.epoch.checked_add(1).ok_or(crate::Error::Device)?;
            client.submitted = 0;
            client.completed = 0;
            client.playing = true;
        }
        Ok(())
    }

    pub fn clock(&self, owner: u64, token: u64) -> Result<(bool, u64, u64, bool), crate::Error> {
        let i = self.slot(owner, token)?;
        let c = self.clients[i];
        Ok((c.playing, c.completed, c.submitted, c.playing && self.writers[i].writable_frames() >= FRAMES))
    }

    pub fn write(&mut self, owner: u64, token: u64, frames: &[[i16; 2]]) -> Result<(), crate::Error> {
        let i = self.slot(owner, token)?;
        if !self.clients[i].playing { return Err(crate::Error::Device); }
        if frames.len() != FRAMES { return Err(crate::Error::InvalidPeriod); }
        if self.writers[i].writable_frames() < FRAMES { return Err(crate::Error::Busy); }
        let submitted = self.clients[i].submitted.checked_add(FRAMES as u64).ok_or(crate::Error::Device)?;
        self.writers[i].write(frames);
        self.clients[i].submitted = submitted;
        Ok(())
    }

    pub fn set_level(&mut self, owner: u64, token: u64, gain: u8, muted: bool) -> Result<(), crate::Error> {
        let i = self.slot(owner, token)?;
        self.mixer.set_level(i, gain, muted);
        Ok(())
    }

    pub fn pump(&mut self, master: u8, device: &mut impl crate::QueuedPlayback)
        -> Result<Option<PeriodReceipt<INPUTS>>, crate::Error>
    {
        Ok(self.mixer.pump(master, device)?.map(|counts| PeriodReceipt {
            nonzero_samples: self.mixer.output.as_flattened().iter().filter(|&&sample| sample != 0).count(),
            contributions: core::array::from_fn(|i| (self.clients[i].token, self.clients[i].epoch, counts[i])),
        }))
    }

    pub fn complete(&mut self, receipt: PeriodReceipt<INPUTS>) {
        for (client, (token, epoch, count)) in self.clients.iter_mut().zip(receipt.contributions) {
            if client.playing && client.token == token && client.epoch == epoch { client.completed += count as u64; }
        }
    }

    pub fn end(&mut self, owner: u64, token: u64) -> Result<(), crate::Error> {
        let i = self.slot(owner, token)?;
        self.mixer.discard_input(i);
        self.clients[i].playing = false;
        Ok(())
    }

    pub fn playing(&self) -> bool { self.clients.iter().any(|c| c.playing) }

    pub fn close(&mut self, owner: u64, token: u64) -> Result<(), crate::Error> {
        let i = self.slot(owner, token)?;
        self.mixer.discard_input(i);
        self.clients[i] = Client::default();
        Ok(())
    }

    pub fn idle(&self) -> bool { self.clients.iter().all(|c| c.token == 0) }
}

/// One permanent ring bank per installed physical output. Allocate each ring
/// in place in the bank instead of constructing the whole bank on the stack.
pub fn playback_bus<const CHANNELS: usize, const N: usize, const FRAMES: usize>()
    -> PlaybackBus<'static, CHANNELS, N, FRAMES>
{
    use alloc::{boxed::Box, vec::Vec};
    extern crate alloc;
    let mut rings = Vec::with_capacity(CHANNELS);
    rings.resize_with(CHANNELS, Stream::new);
    let rings: Box<[Stream<N>; CHANNELS]> = rings.into_boxed_slice().try_into().ok().unwrap();
    PlaybackBus::new(Box::leak(rings))
}

#[cfg(test)]
mod playback_tests {
    use super::*;
    use crate::{Completion, Error, QueuedPlayback};

    #[derive(Default)]
    struct Sink { last: [i16; 4] }
    impl QueuedPlayback for Sink {
        fn try_write_period(&mut self, pcm: &[i16]) -> Result<(), Error> {
            self.last.copy_from_slice(pcm);
            Ok(())
        }
        fn poll_period(&mut self) -> Result<Option<Completion>, Error> { Ok(None) }
    }

    #[test]
    fn only_contributing_live_streams_advance_when_the_device_completes() {
        let mut rings = core::array::from_fn(|_| Stream::<4>::new());
        let mut bus = PlaybackBus::<2, 4, 2>::new(&mut rings);
        let mut sink = Sink::default();
        let music = bus.open(11).unwrap();
        let game = bus.open(12).unwrap();
        assert_eq!(bus.begin(12, music), Err(Error::Device));
        bus.begin(11, music).unwrap();
        bus.begin(12, game).unwrap();
        bus.set_level(12, game, 50, false).unwrap();
        bus.write(11, music, &[[20, -20]; 2]).unwrap();
        bus.write(12, game, &[[8, -8]; 2]).unwrap();
        let first = bus.pump(100, &mut sink).unwrap().unwrap();
        assert_eq!(sink.last, [24, -24, 24, -24]);
        assert_eq!(bus.clock(11, music).unwrap().1, 0);
        bus.close(12, game).unwrap();
        let replacement = bus.open(12).unwrap();
        assert!(replacement > game);
        bus.begin(12, replacement).unwrap();
        bus.complete(first);
        assert_eq!(bus.clock(11, music).unwrap().1, 2);
        assert_eq!(bus.clock(12, replacement).unwrap().1, 0);

        bus.write(11, music, &[[50, -50]; 2]).unwrap();
        let second = bus.pump(50, &mut sink).unwrap().unwrap();
        assert_eq!(sink.last, [25, -25, 25, -25]);
        bus.end(11, music).unwrap();
        bus.begin(11, music).unwrap();
        bus.complete(second);
        assert_eq!(bus.clock(11, music).unwrap().1, 0);
        assert_eq!(bus.clock(12, replacement).unwrap().1, 0);
    }
}
