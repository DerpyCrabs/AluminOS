//! Display acceptance is deliberately separate from guest-shutdown acceptance.
use crate::{Lifecycle, Verdict};
pub const READY: &str = "AluminOS: DISPLAY ready width=1024 height=768";
#[derive(Clone, Copy, Debug, Default)]
pub struct DisplayEvidence {
    pub screenshot_checked: bool,
    pub quit_requested: bool,
    pub quit_acknowledged: bool,
}
pub fn ready(serial: &str) -> bool {
    if !serial.ends_with('\n') || serial.contains("FAIL") {
        return false;
    }
    let lines: Vec<_> = serial.lines().collect();
    let markers: Vec<_> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.contains("DISPLAY ready"))
        .collect();
    let results: Vec<_> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.contains("TEST PASS"))
        .collect();
    markers.len() == 1
        && results.len() == 1
        && *markers[0].1 == READY
        && *results[0].1 == "AluminOS: TEST PASS"
        && markers[0].0 < results[0].0
}
pub fn classify_display(
    code: Option<i32>,
    serial: &str,
    timed_out: bool,
    lifecycle: &Lifecycle,
    evidence: &DisplayEvidence,
) -> Result<Verdict, String> {
    if timed_out
        || code != Some(0)
        || !ready(serial)
        || !evidence.screenshot_checked
        || !evidence.quit_requested
        || !evidence.quit_acknowledged
        || lifecycle.rejected_event
        || lifecycle.shutdowns != ["host-qmp-quit"]
    {
        return Err(format!("display requires exact serial markers, checked scanout and clean acknowledged host quit: exit={code:?} timeout={timed_out} {lifecycle:?} {evidence:?}"));
    }
    Ok(Verdict::Pass)
}
