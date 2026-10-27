//! Host evidence for the x86 native keyboard/pointer guest. No text/IME claim.
use crate::{display, display::DisplayEvidence, Arch, Lifecycle, Verdict};
use serde_json::{json, Value};

pub const READY: &str = "AluminOS: INPUT ready keyboard=1 pointer=1";
pub const RESULT: &str = "AluminOS: INPUT result keys=ab pointer=620,335 window=568,320 size=300x220";
pub const COMMAND_COUNT: u8 = 13;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputEvidence {
    pub baseline_checked: bool,
    pub commands_acknowledged: u8,
    pub final_checked: bool,
}

/// Inspect completed lines only while the guest is still writing. Reject malformed,
/// duplicate, or reordered markers; a partial line never authorizes host input.
pub(crate) fn progress(serial: &str) -> Result<usize, String> {
    if serial.contains("FAIL") {
        return Err("input guest failure".into());
    }
    let expected = [READY, RESULT, display::READY, "AluminOS: TEST PASS"];
    let mut stage = 0;
    for line in serial
        .split_inclusive('\n')
        .filter_map(|s| s.strip_suffix('\n'))
    {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.contains("INPUT") || line.contains("DISPLAY ready") || line.contains("TEST PASS") {
            if expected.get(stage) != Some(&line) {
                return Err(format!("unexpected input marker: {line}"));
            }
            stage += 1;
        }
    }
    Ok(stage)
}

pub fn ready(serial: &str) -> bool {
    serial.ends_with('\n') && progress(serial) == Ok(1)
}
pub fn classify_input(
    arch: Arch,
    code: Option<i32>,
    serial: &str,
    timed_out: bool,
    lifecycle: &Lifecycle,
    display: &DisplayEvidence,
    input: &InputEvidence,
) -> Result<Verdict, String> {
    if arch != Arch::X86_64
        || !serial.ends_with('\n')
        || progress(serial) != Ok(4)
        || !input.baseline_checked
        || input.commands_acknowledged != COMMAND_COUNT
        || !input.final_checked
    {
        return Err(format!(
            "input requires ordered native markers and baseline/actions/final scanout: {input:?}"
        ));
    }
    display::classify_display(code, serial, timed_out, lifecycle, display)
}

/// QMP absolute axes use 0..32767 (not screen pixels). Round to the nearest
/// representable coordinate; the native desktop maps endpoints to extent - 1.
pub fn command(index: u8) -> Option<Value> {
    let point = |x: u32, y: u32| {
        json!([
            {"type":"abs", "data":{"axis":"x", "value":(x * 32767 + 511) / 1023}},
            {"type":"abs", "data":{"axis":"y", "value":(y * 32767 + 383) / 767}}
        ])
    };
    let events = match index {
        0 => point(500, 255),
        1 | 3 | 5 | 7 => json!([{"type":"btn", "data":{"down":index == 1 || index == 5, "button":"left"}}]),
        2 | 8 => point(620, 335),
        4 => point(984, 616),
        6 => point(864, 536),
        9..=12 => json!([{"type":"key", "data":{"down":index % 2 == 1,
            "key":{"type":"qcode", "data":if index < 11 { "a" } else { "b" }}}}]),
        _ => return None,
    };
    Some(
        json!({"execute":"input-send-event", "arguments":{"events":events}, "id":format!("input-action-{index}")}),
    )
}
