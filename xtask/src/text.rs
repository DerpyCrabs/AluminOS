//! Native text scenario evidence. Pixels check geometry/ink, serial checks content.
use crate::{display, display::DisplayEvidence, input::InputEvidence, Arch, Lifecycle, Verdict};
use serde_json::{json, Value};

pub const READY: &str = "AluminOS: TEXT ready editors=2";
pub const PREEDIT: &str = "AluminOS: TEXT preedit=acute text=caf";
pub const PINYIN: &str = "AluminOS: TEXT preedit=pinyin spelling=nihao";
pub const PINYIN_COMMAND_COUNT: u8 = 31;
pub const RESULT: &str =
    "AluminOS: TEXT result source=café 你好 destination=café 你好 composition=system clipboard=system";
pub const COMMAND_COUNT: u8 = 46;
pub const PREEDIT_COMMAND_COUNT: u8 = 13;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextEvidence {
    pub input: InputEvidence,
    pub preedit_checked: bool,
    pub pinyin_checked: bool,
}

pub(crate) fn progress(serial: &str) -> Result<usize, String> {
    if serial.contains("FAIL") {
        return Err("text guest failure".into());
    }
    let expected = [
        READY,
        PREEDIT,
        PINYIN,
        RESULT,
        display::READY,
        "AluminOS: TEST PASS",
    ];
    let mut stage = 0;
    for line in serial
        .split_inclusive('\n')
        .filter_map(|s| s.strip_suffix('\n'))
    {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.contains("TEXT") || line.contains("DISPLAY ready") || line.contains("TEST PASS") {
            if expected.get(stage) != Some(&line) {
                return Err(format!("unexpected text marker: {line}"));
            }
            stage += 1;
        }
    }
    Ok(stage)
}

pub fn ready(serial: &str) -> bool {
    serial.ends_with('\n') && progress(serial) == Ok(1)
}

pub fn classify_text(
    arch: Arch,
    code: Option<i32>,
    serial: &str,
    timed_out: bool,
    lifecycle: &Lifecycle,
    display: &DisplayEvidence,
    text: &TextEvidence,
) -> Result<Verdict, String> {
    if arch != Arch::X86_64
        || !serial.ends_with('\n')
        || progress(serial) != Ok(6)
        || !text.input.baseline_checked
        || !text.preedit_checked
        || !text.pinyin_checked
        || text.input.commands_acknowledged != COMMAND_COUNT
        || !text.input.final_checked
    {
        return Err(format!(
            "text requires ordered native markers, 46 ACKs and four checked scanouts: {text:?}"
        ));
    }
    display::classify_display(code, serial, timed_out, lifecycle, display)
}

/// One acknowledged QMP command per step; these are QEMU qcodes, not characters.
pub fn command(index: u8) -> Option<Value> {
    let events = match index {
        0 | 39 => {
            let (x, y) = if index == 0 {
                (160u32, 180u32)
            } else {
                (700, 310)
            };
            json!([
                {"type":"abs", "data":{"axis":"x", "value":(x * 32767 + 511) / 1023}},
                {"type":"abs", "data":{"axis":"y", "value":(y * 32767 + 383) / 767}}
            ])
        }
        1 | 2 | 40 | 41 => {
            json!([{"type":"btn", "data":{"down":index == 1 || index == 40,"button":"left"}}])
        }
        _ => {
            let (key, down) = match index {
                3 => ("c", true),
                4 => ("c", false),
                5 => ("a", true),
                6 => ("a", false),
                7 => ("f", true),
                8 => ("f", false),
                9 => ("alt", true),
                10 => ("apostrophe", true),
                11 => ("apostrophe", false),
                12 => ("alt", false),
                13 => ("e", true),
                14 => ("e", false),
                15 | 18 | 31 => ("spc", true),
                16 | 19 | 32 => ("spc", false),
                17 | 33 | 42 => ("ctrl", true),
                20 | 38 | 45 => ("ctrl", false),
                21 => ("n", true), 22 => ("n", false),
                23 => ("i", true), 24 => ("i", false),
                25 => ("h", true), 26 => ("h", false),
                27 | 34 => ("a", true), 28 | 35 => ("a", false),
                29 => ("o", true), 30 => ("o", false),
                36 => ("c", true), 37 => ("c", false),
                43 => ("v", true), 44 => ("v", false),
                _ => return None,
            };
            json!([{"type":"key","data":{"down":down,"key":{"type":"qcode","data":key}}}])
        }
    };
    Some(
        json!({"execute":"input-send-event","arguments":{"events":events},"id":format!("text-action-{index}")}),
    )
}
