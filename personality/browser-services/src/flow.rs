//! Owner-local response flow. Read permission returns only after every callback
//! in the last decoded batch has retired, including nested/cancelled callbacks.
#[derive(Debug, Default)]
pub struct DeliveryFlow {
    pending: usize,
    paused: bool,
    terminal: bool,
}
impl DeliveryFlow {
    pub fn initially_paused() -> Self { Self { paused: true, ..Self::default() } }
    pub fn blocks_reads(&self) -> bool { self.paused || self.pending != 0 || self.terminal }
    pub fn set_paused(&mut self, paused: bool) { self.paused = paused; }
    pub fn retain_body(&mut self) -> Result<(), ()> {
        if self.terminal { return Err(()); }
        self.pending = self.pending.checked_add(1).ok_or(())?;
        Ok(())
    }
    pub fn release_body(&mut self) -> Result<(), ()> {
        self.pending = self.pending.checked_sub(1).ok_or(())?;
        Ok(())
    }
    pub fn finish(&mut self) { self.terminal = true; }
    pub fn retired(&self) -> bool { self.terminal && self.pending == 0 }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn consumer_resume_waits_for_every_owned_callback() {
        let mut flow = DeliveryFlow::initially_paused();
        assert!(flow.blocks_reads());
        flow.set_paused(false); assert!(!flow.blocks_reads());
        flow.retain_body().unwrap(); flow.retain_body().unwrap();
        flow.set_paused(true); flow.set_paused(false);
        flow.release_body().unwrap(); assert!(flow.blocks_reads());
        flow.release_body().unwrap(); assert!(!flow.blocks_reads());
        assert!(flow.release_body().is_err());
    }
    #[test]
    fn cancellation_retires_after_captures_without_reopening_network_reads() {
        let mut flow = DeliveryFlow::initially_paused();
        flow.retain_body().unwrap(); flow.finish();
        flow.set_paused(false); assert!(flow.blocks_reads()); assert!(!flow.retired());
        flow.release_body().unwrap(); assert!(flow.retired()); assert!(flow.blocks_reads());
        assert!(flow.retain_body().is_err());
    }
    #[test]
    fn explicit_pause_survives_batch_retirement() {
        let mut flow = DeliveryFlow::initially_paused();
        flow.retain_body().unwrap(); flow.release_body().unwrap();
        assert!(flow.blocks_reads());
        flow.finish(); assert!(flow.retired());
    }
}
