//! Non-reused stream authority, independent of scheduler and device mechanics.
pub struct Session {next:u64,active:Option<(u64,u64)>}
impl Default for Session {fn default()->Self {Self::new()}}
impl Session {
    pub const fn new()->Self {Self{next:1,active:None}}
    pub fn open(&mut self,owner:u64)->Option<u64>{
        if owner==0 || self.active.is_some(){return None;}
        let token=self.next;let next=token.checked_add(1)?;
        if token==0{return None;}
        self.next=next;self.active=Some((owner,token));Some(token)
    }
    pub fn owns(&self,owner:u64,token:u64)->bool{token!=0 && self.active==Some((owner,token))}
    pub fn close(&mut self,owner:u64,token:u64)->bool{
        if !self.owns(owner,token){return false;}self.active=None;true
    }
    pub fn idle(&self)->bool{self.active.is_none()}
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_and_foreign_workers_cannot_submit_or_release(){
        let mut s=Session::default();assert_eq!(s.open(0),None);
        let first=s.open(4).unwrap();assert!(!s.idle());assert_eq!(s.open(5),None);
        assert!(!s.owns(5,first));assert!(!s.close(5,first));assert!(s.owns(4,first));
        assert!(s.close(4,first));assert!(s.idle());let second=s.open(4).unwrap();
        assert!(second>first);assert!(!s.owns(4,first));assert!(!s.close(4,first));assert!(s.owns(4,second));
    }
    #[test]
    fn token_exhaustion_never_reuses_authority(){
        let mut s=Session{next:u64::MAX,active:None};assert_eq!(s.open(1),None);assert!(s.idle());
        assert_eq!(s.open(1),None);
    }
}

/// Device-independent output level. Keep mute and the saved level in one
/// atomic word so that input and PCM workers never need a shared lock.
pub(crate) struct OutputVolume(core::sync::atomic::AtomicU8);
pub(crate) static OUTPUT_VOLUME: OutputVolume = OutputVolume::new();
#[derive(Clone, Copy)]
pub(crate) enum Adjustment { Louder, Quieter, ToggleMute }

impl OutputVolume {
    const MUTED: u8 = 128;
    const fn new() -> Self { Self(core::sync::atomic::AtomicU8::new(100)) }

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

pub(crate) fn prepare_pcm<const N: usize>(samples: [i16; N], volume: bool) -> ([i16; N], u64) {
    OUTPUT_VOLUME.prepare(samples, volume)
}

impl OutputVolume {
    fn prepare<const N: usize>(&self, mut samples: [i16; N], apply: bool) -> ([i16; N], u64) {
        if apply {
            let level = self.0.load(core::sync::atomic::Ordering::Relaxed);
            if level & Self::MUTED != 0 {
                samples.fill(0);
            } else if level != 100 {
                for sample in &mut samples {
                    *sample = (i32::from(*sample) * i32::from(level) / 100) as i16;
                }
            }
        }
        let nonzero = samples.iter().filter(|&&sample| sample != 0).count() as u64;
        (samples, nonzero)
    }
}

#[cfg(test)]
#[test]
fn master_volume_restores_level_after_mute_and_preserves_input() {
    let volume = OutputVolume::new();
    let pcm = [i16::MIN, i16::MAX];
    assert_eq!(volume.prepare(pcm, true), (pcm, 2));
    volume.adjust(Adjustment::Quieter);
    assert_eq!(volume.prepare(pcm, true).0, [-31129, 31128]);
    volume.adjust(Adjustment::ToggleMute);
    assert_eq!(volume.prepare(pcm, true).0, [0, 0]);
    volume.adjust(Adjustment::ToggleMute);
    assert_eq!(volume.prepare(pcm, true).0, [-31129, 31128]);
    volume.adjust(Adjustment::Louder);
    assert_eq!(volume.prepare(pcm, true).0, pcm);
}
