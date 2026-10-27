//! Genuine native browser acceptance: physical input, actual scanout and HTTPS.
use crate::{display::DisplayEvidence, text::TextEvidence, Arch, Lifecycle, Verdict};
use serde_json::{json, Value};

pub const REUSE: &str = "AluminOS: OWNED-VA cycles=16 address-reuse=verified guards=inspected";
pub const READY: &str = "AluminOS: BROWSER entry-result=0 startup=ready";
pub fn pinyin_presented(serial: &str) -> bool {
    serial.split_inclusive('\n').filter_map(|line|line.strip_suffix('\n'))
        .any(|line|line.trim_end_matches('\r')=="AluminOS: browser-native preedit=nihao presented")
}
pub const COMMAND_COUNT: u8 = 108;
pub const CHROME_COMMAND_COUNT: u8 = 90;
pub const PINYIN_COMMAND_COUNT: u8 = 33;
pub const PREEDIT_COMMAND_COUNT: u8 = 43;

pub fn chrome_presented(serial:&str)->bool {
    serial.lines().any(|l| l.trim_end_matches('\r')=="AluminOS: browser-native url text=你好 presented") && serial.ends_with('\n')
}
pub fn latin_presented(serial:&str)->bool {
    serial.split_inclusive('\n').filter_map(|l|l.strip_suffix('\n'))
        .any(|l|l.trim_end_matches('\r')=="AluminOS: browser-native url latin-edit=browserx presented")
}
pub fn navigated(serial:&str)->bool {
    let mut stage=0;
    let mut request=None;
    for line in serial.split_inclusive('\n').filter_map(|l|l.strip_suffix('\n')) {
        let line=line.trim_end_matches('\r');
        if line=="AluminOS: browser-native url navigate=https://aluminos.test/browser accepted" {
            if stage!=0 {return false;}stage=1;
        }else if stage!=0 {
            let Some(record)=line.strip_prefix("AluminOS: browser-response id=") else {continue};
            let Some((id,data))=record.split_once(' ') else{return false};
            let Ok(id)=id.parse::<u64>() else{return false};
            if stage==1 {
                if id<=1 || data!="headers=200 fields=5" {return false;}
                request=Some(id);stage=2;
            }else if request==Some(id) {
                if let Some(n)=data.strip_prefix("bytes=") {
                    if (stage==2||stage==3) && n.parse::<usize>().is_ok_and(|n|n>0) {stage=3;} else{return false;}
                }else if data=="finish=0" && stage==3 {stage=4;}
                else{return false;}
            }
        }
    }
    stage==4
}
/// Hold the next physical event until the actual presented editor/response is observed.
pub fn advance(serial:&str,count:u8)->bool {
    (count!=PINYIN_COMMAND_COUNT || pinyin_presented(serial))
      && (count!=CHROME_COMMAND_COUNT || chrome_presented(serial))
      && (count!=104 || latin_presented(serial))
}

/// The page's native request must complete after successful real engine startup.
/// Other resource requests may exist; they cannot substitute for request one.
pub fn ready(serial: &str) -> Result<bool, String> {
    if serial.contains("FAIL") || serial.contains("BROWSER fatal")
        || serial.contains("BROWSER terminal") || serial.contains("BROWSER pump-result=")
        || serial.contains("BROWSER unexpected-owner-exit=") {
        return Err("browser guest failure".into());
    }
    let mut reused=false;
    let mut started=false;
    let mut headers=false;
    let mut bytes=false;
    let mut finished=false;
    for line in serial.split_inclusive('\n').filter_map(|s|s.strip_suffix('\n')) {
        let line=line.strip_suffix('\r').unwrap_or(line);
        if line.starts_with("AluminOS: OWNED-VA ") {
            if reused || started || line!=REUSE {return Err("owned VA reuse evidence".into());}
            reused=true;
        } else if line.contains("BROWSER entry-result=") {
            if !reused || started || line!=READY {return Err("conflicting browser startup".into());}
            started=true;
        } else if let Some(record)=line.strip_prefix("AluminOS: browser-response id=1 ") {
            if !started || finished {return Err("out-of-order browser response".into());}
            if record.starts_with("headers=") {
                if headers || record!="headers=200 fields=5" {return Err("browser response headers".into());}
                headers=true;
            } else if let Some(n)=record.strip_prefix("bytes=") {
                if !headers || n.parse::<usize>().ok().filter(|n|*n>0).is_none() {return Err("browser response body".into());}
                bytes=true;
            } else if record=="finish=0" && bytes {finished=true;}
            else {return Err("browser response failure".into());}
        }
    }
    Ok(finished && serial.ends_with('\n'))
}

pub fn verify_https(serial:&str, server:&str, nonce:&str)->Result<(),String> {
    if !crate::network::valid_nonce(nonce) || !ready(serial)? {
        return Err("browser HTTPS evidence incomplete".into());
    }
    if !navigated(serial) || server!=format!("GET /browser host=aluminos.test nonce={nonce}\nBROWSER RESPONSE 200 nonce={nonce}\n").repeat(2) {
        return Err("browser requires its exact nonce-bound host HTTPS response".into());
    }
    Ok(())
}

pub fn classify(arch:Arch, code:Option<i32>, serial:&str, timed_out:bool,
    lifecycle:&Lifecycle, display:&DisplayEvidence, evidence:&TextEvidence)->Result<Verdict,String> {
    if arch!=Arch::X86_64 || code!=Some(0) || timed_out || !ready(serial)?
        || !evidence.input.baseline_checked || !evidence.preedit_checked
        || !chrome_presented(serial) || !latin_presented(serial) || !navigated(serial) || !pinyin_presented(serial) || !evidence.pinyin_checked || !evidence.input.final_checked || evidence.input.commands_acknowledged!=COMMAND_COUNT
        || !display.screenshot_checked || !display.quit_requested || !display.quit_acknowledged
        || lifecycle.rejected_event || lifecycle.shutdowns!=["host-qmp-quit"] {
        return Err(format!("browser requires HTTPS startup, 108 ordered ACKs, resize/IME scanouts and clean acknowledged quit: {evidence:?} {display:?} {lifecycle:?}"));
    }
    Ok(Verdict::Pass)
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Action { Capture(&'static str), Input(u8), Quit }
#[derive(Default)]
pub struct Sequence {pub evidence:TextEvidence,pending:Option<Action>,focus_checked:bool,source_focus_checked:bool,resized_checked:bool,edited_checked:bool,chrome_checked:bool}
impl Sequence {
    pub fn next(&mut self)->Result<Action,String> {
        if self.pending.is_some() {return Err("browser command still pending".into());}
        let e=&self.evidence;
        let action=if !e.input.baseline_checked {Action::Capture("baseline")}
        else if e.input.commands_acknowledged==3 && !self.source_focus_checked {Action::Capture("source-focus")}
        else if e.input.commands_acknowledged==PINYIN_COMMAND_COUNT && !e.pinyin_checked {Action::Capture("pinyin")}
        else if e.input.commands_acknowledged==PREEDIT_COMMAND_COUNT && !e.preedit_checked {Action::Capture("preedit")}
        else if e.input.commands_acknowledged==54 && !self.focus_checked {Action::Capture("focus")}
        else if e.input.commands_acknowledged==62 && !self.resized_checked {Action::Capture("resized")}
        else if e.input.commands_acknowledged==66 && !self.edited_checked {Action::Capture("edited")}
        else if e.input.commands_acknowledged==CHROME_COMMAND_COUNT && !self.chrome_checked {Action::Capture("chrome")}
        else if e.input.commands_acknowledged<COMMAND_COUNT {Action::Input(e.input.commands_acknowledged)}
        else if !e.input.final_checked {Action::Capture("final")} else {Action::Quit};
        self.pending=Some(action);Ok(action)
    }
    pub fn acknowledge(&mut self,id:&str,checked:bool)->Result<(),String> {
        let action=self.pending.take().ok_or("browser ACK without command")?;
        if id!=action.id() {return Err("browser ACK out of order".into());}
        match action {
            Action::Input(_)=>self.evidence.input.commands_acknowledged+=1,
            Action::Capture("baseline")=>self.evidence.input.baseline_checked=checked,
            Action::Capture("preedit")=>self.evidence.preedit_checked=checked,
            Action::Capture("pinyin")=>self.evidence.pinyin_checked=checked,
            Action::Capture("final")=>self.evidence.input.final_checked=checked,
            Action::Capture("edited")=>self.edited_checked=checked,
            Action::Capture("chrome")=>self.chrome_checked=checked,
            Action::Capture("focus")=>self.focus_checked=checked,
            Action::Capture("source-focus")=>self.source_focus_checked=checked,
            Action::Capture("resized")=>self.resized_checked=checked,
            Action::Quit=>(),
            _=>return Err("unknown browser capture".into()),
        }
        Ok(())
    }
}
impl Action {
    pub fn id(self)->String {match self {
        Self::Capture(phase)=>format!("browser-{phase}"),
        Self::Input(i)=>format!("browser-action-{i}"),Self::Quit=>"display-quit".into(),
    }}
}

/// Ordered physical QEMU events. No DOM/text injection or guest-memory writes.
pub fn command(index:u8)->Option<Value> {
    if index>=66 {
        const KEYS:[(&str,bool);42]=[
            ("ctrl",true),("l",true),("l",false),("ctrl",false),
            ("ctrl",true),("c",true),("c",false),("ctrl",false),
            ("ctrl",true),("spc",true),("spc",false),("ctrl",false),
            ("n",true),("n",false),("i",true),("i",false),("h",true),("h",false),
            ("a",true),("a",false),("o",true),("o",false),("spc",true),("spc",false),
            ("ctrl",true),("a",true),("a",false),("v",true),("v",false),("ctrl",false),
            ("ctrl",true),("spc",true),("spc",false),("ctrl",false),
            ("end",true),("end",false),("x",true),("x",false),("backspace",true),("backspace",false),
            ("ret",true),("ret",false)];
        let (key,down)=*KEYS.get(usize::from(index-66))?;
        return Some(json!({"execute":"input-send-event","arguments":{"events":[{"type":"key","data":{"down":down,"key":{"type":"qcode","data":key}}}]},"id":Action::Input(index).id()}));
    }

    if (19..39).contains(&index) {
        let (key,down)=match index-19 {
            0|16=>("ctrl",true),1|17=>("spc",true),2|18=>("spc",false),3|19=>("ctrl",false),
            4=>("n",true),5=>("n",false),6=>("i",true),7=>("i",false),
            8=>("h",true),9=>("h",false),10=>("a",true),11=>("a",false),
            12=>("o",true),13=>("o",false),14=>("esc",true),15=>("esc",false),_=>unreachable!(),
        };
        return Some(json!({"execute":"input-send-event","arguments":{"events":[{"type":"key","data":{"down":down,"key":{"type":"qcode","data":key}}}]},"id":Action::Input(index).id()}));
    }
    let original=if index>=39 {index-20}else{index};
    let events=match original {
        0|31|38|40|42|44=>{let(x,y)=match original {0=>(100u32,330u32),31=>(550,330),38|44=>(988,732),_=>(868,632)};
            json!([{"type":"abs","data":{"axis":"x","value":(x*32767+511)/1023}},
                {"type":"abs","data":{"axis":"y","value":(y*32767+383)/767}}])},
        1|2|32|33|39|41|43|45=>json!([{"type":"btn","data":{"down":matches!(original,1|32|39|43),"button":"left"}}]),
        _=>{let(key,down)=match original {
            3|7|25|34=>("ctrl",true),6|10|30|37=>("ctrl",false),
            4|35=>("v",true),5|36=>("v",false),8=>("z",true),9=>("z",false),
            11=>("x",true),12=>("x",false),13|28=>("c",true),14|29=>("c",false),
            15|26=>("a",true),16|27=>("a",false),17=>("f",true),18=>("f",false),
            19=>("alt",true),20=>("apostrophe",true),21=>("apostrophe",false),22=>("alt",false),
            23=>("e",true),24=>("e",false),_=>return None};
            json!([{"type":"key","data":{"down":down,"key":{"type":"qcode","data":key}}}])}
    };
    Some(json!({"execute":"input-send-event","arguments":{"events":events},"id":Action::Input(index).id()}))
}

/// Preserve the network clock gate while admitting only the reviewed physical
/// input sequence and its successful, ordered acknowledgments.
pub fn verify_qmp_clock(transcript: &str) -> Result<(), String> {
    let mut filtered = String::new();
    let (mut resumed, mut started, mut quit) = (false, false, false);
    let mut next = 0u8;
    let mut pending: Option<String> = None;
    if !transcript.ends_with('\n') { return Err("truncated browser QMP evidence".into()); }
    for line in transcript.lines() {
        let value: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
        if value["event"] == "RESUME" { resumed = true; }
        if value["id"] == "start" && value.get("return").is_some() { started = true; }
        if let Some(cmd) = value.get("host-command") {
            if cmd["execute"] == "input-send-event" {
                if !resumed || !started || quit || pending.is_some() || command(next).as_ref() != Some(cmd) {
                    return Err("unexpected browser clock input command".into());
                }
                pending = Some(Action::Input(next).id());
                continue;
            }
            if cmd["execute"] == "quit" { quit = true; }
        }
        if value["id"].as_str().is_some_and(|id| id.starts_with("browser-action-")) {
            if value["id"].as_str() != pending.as_deref() || value.get("return") != Some(&json!({})) || value.get("error").is_some() {
                return Err("unexpected browser clock input acknowledgment".into());
            }
            pending = None;
            next += 1;
            continue;
        }
        filtered.push_str(line);
        filtered.push('\n');
    }
    if next != COMMAND_COUNT || pending.is_some() { return Err("incomplete browser clock input sequence".into()); }
    crate::network::verify_qmp_clock(&filtered)
}
