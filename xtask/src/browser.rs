//! Genuine native browser acceptance: physical input, actual scanout and HTTPS.
use crate::{display::DisplayEvidence, text::TextEvidence, Arch, Lifecycle, Verdict};
use serde_json::{json, Value};

pub const REUSE: &str = "AluminOS: OWNED-VA cycles=16 address-reuse=verified guards=inspected";
pub const READY: &str = "AluminOS: BROWSER entry-result=0 startup=ready";
/// BrowserExt4 shares the diagnostic QMP pump, but has its own mandatory
/// page, pixel and on-disk validators. Only outcome.json certifies that run;
/// the unrelated Google-search diagnostic must not be attached to it.
pub fn needs_diagnostic_notice(case: crate::ImageCase) -> bool {
    case.is_diagnostic_browser() && case != crate::ImageCase::BrowserExt4
}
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

/// ARM activation gate only: one real HTTPS document and its checked raster.
/// Deliberately does not claim navigation, IME, Google or benchmark acceptance.
pub fn verify_startup_https(serial: &str, server: &str, nonce: &str) -> Result<(), String> {
    if !crate::network::valid_nonce(nonce) || !ready(serial)?
        || server != format!("GET /browser host=aluminos.test nonce={nonce}\nBROWSER RESPONSE 200 nonce={nonce}\n") {
        return Err("browser startup requires its real nonce-bound HTTPS response".into());
    }
    Ok(())
}
pub fn classify_startup(code: Option<i32>, serial: &str, timed_out: bool,
    lifecycle: &Lifecycle, display: &DisplayEvidence, evidence: &TextEvidence) -> Result<Verdict, String> {
    if code != Some(0) || timed_out || !ready(serial)? || !evidence.input.baseline_checked
        || evidence.input.commands_acknowledged != 0 || !display.screenshot_checked
        || !display.quit_requested || !display.quit_acknowledged || lifecycle.rejected_event
        || lifecycle.shutdowns != ["host-qmp-quit"] {
        return Err(format!("browser startup requires checked real raster and clean quit: {evidence:?} {display:?} {lifecycle:?}"));
    }
    Ok(Verdict::Pass)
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

/// Stop diagnostics on concrete guest failures without requiring fixture startup.
pub fn google_fatal(serial:&str)->bool {
    ["BROWSER fatal", "BROWSER terminal", "BROWSER pump-result=", "BROWSER unexpected-owner-exit=",
     "Stack smashing detected!", "VERIFICATION FAILED:", "panicked at", "TEST FAIL", "native-services fatal"]
        .iter().any(|marker| serial.contains(marker))
}
/// Deliberately has no success branch: actual Google search is still unverified.
pub fn classify_google_diagnostic(serial:&str)->Result<Verdict,String> {
    Err(if google_fatal(serial) {"unverified: Google diagnostic guest failed"}
        else {"unverified: actual Google search interaction has not been verified"}.into())
}

/// Lifecycle half only. Caller must also validate the HTTPS page result,
/// final success pixels and independently extracted persistent database.
pub fn classify_ext4_startup(code:Option<i32>,serial:&str,timed_out:bool,lifecycle:&Lifecycle,display:&DisplayEvidence)->Result<Verdict,String>{
    let lines:Vec<_>=serial.lines().collect();
    let titles=lines.iter().filter(|line|matches!(**line,"AluminOS: current-browser title=EXT4 profile write verified"|"AluminOS: current-browser title=EXT4 profile read verified")).count();
    if code!=Some(0)||timed_out||google_fatal(serial)||serial.contains("EXT4 profile FAILED")
        ||lines.iter().filter(|line|**line==READY).count()!=1||titles!=1
        ||lines.iter().filter(|line|**line=="AluminOS: EXT4 browser root=mounted profile=/home/browser/profiles").count()!=1
        ||!display.screenshot_checked||!display.quit_requested||!display.quit_acknowledged
        ||lifecycle.rejected_event||lifecycle.shutdowns!=["host-qmp-quit"]{
        return Err("ext4 browser requires real page completion and acknowledged QMP shutdown".into())
    }
    Ok(Verdict::Pass)
}

/// Official page load is diagnostic until real completion/metrics are integrated.
pub fn classify_speedometer_diagnostic(serial:&str)->Result<Verdict,String> {
    Err(if google_fatal(serial) {"unverified: Speedometer diagnostic guest failed"}
        else {"unverified: official Speedometer completion and metrics have not been verified"}.into())
}

/// Official default Speedometer 2.0 suite identities and their third step.
/// Source: pinned resources/tests.js; the disabled MailClient is excluded.
pub const SPEEDOMETER20_SUITES: [(&str, &str); 16] = [
    ("VanillaJS-TodoMVC", "DeletingAllItems"),
    ("Vanilla-ES2015-TodoMVC", "DeletingItems"),
    ("Vanilla-ES2015-Babel-Webpack-TodoMVC", "DeletingItems"),
    ("React-TodoMVC", "DeletingAllItems"),
    ("React-Redux-TodoMVC", "DeletingItems"),
    ("EmberJS-TodoMVC", "DeletingItems"),
    ("EmberJS-Debug-TodoMVC", "DeletingItems"),
    ("BackboneJS-TodoMVC", "DeletingAllItems"),
    ("AngularJS-TodoMVC", "DeletingAllItems"),
    ("Angular2-TypeScript-TodoMVC", "DeletingItems"),
    ("VueJS-TodoMVC", "DeletingAllItems"),
    ("jQuery-TodoMVC", "DeletingAllItems"),
    ("Preact-TodoMVC", "DeletingItems"),
    ("Inferno-TodoMVC", "DeletingItems"),
    ("Elm-TodoMVC", "DeletingItems"),
    ("Flight-TodoMVC", "DeletingItems"),
];
fn result_fields(value: &Value, names: &[&str]) -> bool {
    value.as_object().is_some_and(|object| object.len() == names.len()
        && names.iter().all(|name| object.contains_key(*name)))
}
fn result_number(value: &Value, positive: bool) -> bool {
    value.as_f64().is_some_and(|n| n.is_finite() && if positive { n > 0.0 } else { n >= 0.0 })
}
fn result_display_number(value: &Value) -> bool {
    value.as_str().is_some_and(|text| text.trim() == text
        && serde_json::from_str::<Value>(text).ok().is_some_and(|number| result_number(&number, true)))
}
// Value parsing validates syntax but permits repeated object names. Native
// JSON.stringify emits unique names; reject ambiguous original JSON at every
// nesting level, including escaped aliases of the same key.
fn result_unique_keys(text: &str) -> bool {
    enum Container { Object(Vec<String>, bool), Array }
    let mut stack = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => stack.push(Container::Object(Vec::new(), true)),
            b'[' => stack.push(Container::Array),
            b'}' | b']' => { stack.pop(); }
            b',' => { if let Some(Container::Object(_, key)) = stack.last_mut() { *key = true; } }
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' { i += 2; }
                    else if bytes[i] == b'"' { i += 1; break; }
                    else { i += 1; }
                }
                if let Some(Container::Object(keys, key)) = stack.last_mut() {
                    if *key {
                        let Ok(name) = serde_json::from_str::<String>(&text[start..i]) else { return false; };
                        if keys.contains(&name) { return false; }
                        keys.push(name);
                        *key = false;
                    }
                }
                continue;
            }
            _ => (),
        }
        i += 1;
    }
    stack.is_empty()
}
pub fn valid_speedometer_result(text: &str) -> bool {
    text.len() <= 1024*1024 && result_unique_keys(text) && serde_json::from_str(text).ok().is_some_and(|value| speedometer20_schema(&value))
}
fn speedometer20_schema(value: &Value) -> bool {
    if !result_fields(value, &["version","title","url","readyState","summaryClass","resultNumber",
        "measuredValues","confidence","resultsWithStatistics","observations"])
        || value["version"] != "2.0" || value["url"] != "https://aluminos.test/speedometer/"
        || value["readyState"] != "complete" || !value["title"].is_string()
        || !value["confidence"].is_string() || !value["resultsWithStatistics"].is_string()
        || !value["summaryClass"].as_str().is_some_and(|s| s.split_ascii_whitespace().any(|c| c == "selected"))
        || !result_display_number(&value["resultNumber"])
    { return false; }
    let o = &value["observations"];
    if !result_fields(o, &["query","viewportWidth","viewportHeight","devicePixelRatio","iterationCount",
        "stepCount","finishedTestCount","suitesCount","displayUnit"])
        || o["query"] != "" || o["iterationCount"] != 10 || o["suitesCount"] != 16
        || o["stepCount"] != 480 || o["finishedTestCount"] != 480 || o["displayUnit"] != "runs/min"
        || !o["viewportWidth"].as_u64().is_some_and(|n| n >= 850)
        || !o["viewportHeight"].as_u64().is_some_and(|n| n >= 650)
        || !result_number(&o["devicePixelRatio"], true)
    { return false; }
    let Some(iterations) = value["measuredValues"].as_array() else { return false; };
    iterations.len() == 10 && iterations.iter().all(|iteration| {
        if !result_fields(iteration, &["tests","total","mean","geomean","score"])
            || !["total","mean","geomean","score"].iter().all(|key| result_number(&iteration[*key], true))
        { return false; }
        let Some(suites) = iteration["tests"].as_object() else { return false; };
        suites.len() == 16 && SPEEDOMETER20_SUITES.iter().all(|(name, deletion)| {
            let Some(suite) = suites.get(*name) else { return false; };
            if !result_fields(suite, &["tests","total"]) || !result_number(&suite["total"], false) { return false; }
            let Some(steps) = suite["tests"].as_object() else { return false; };
            steps.len() == 3 && ["Adding100Items", "CompletingAllItems", *deletion].iter().all(|name| {
                let Some(step) = steps.get(*name) else { return false; };
                result_fields(step, &["tests","total"]) && result_number(&step["total"], false)
                    && result_fields(&step["tests"], &["Sync","Async"])
                    && result_number(&step["tests"]["Sync"], false) && result_number(&step["tests"]["Async"], false)
            })
        })
    })
}
/// Retain the original native JSON bytes; validation never calculates a score.
/// Only newline-committed kind1 reports count. Truncated final serial lines are
/// pending. A complete malformed/duplicate result is a diagnostic error.
pub fn capture_speedometer20_result(serial: &str) -> Result<Option<String>, String> {
    let mut captured = None;
    for line in serial.split_inclusive('\n').filter_map(|line| line.strip_suffix('\n')) {
        let line = line.trim_end_matches('\r');
        let Some((_, report)) = line.split_once("observation kind=1 ") else { continue; };
        if !report.contains(" json=") {
            if report.starts_with("status=1 ") { continue; }
            return Err("malformed/failed complete Speedometer native observation".into());
        }
        if captured.is_some() { return Err("duplicate Speedometer native result".into()); }
        let (header, original) = report.split_once(" json=").unwrap();
        let fields: Vec<_> = header.split_ascii_whitespace().collect();
        if fields.len() != 2 || !fields[0].strip_prefix("ns=").is_some_and(|n| n.parse::<u64>().is_ok()) {
            return Err("malformed Speedometer observation header".into());
        }
        let bytes = fields[1].strip_prefix("bytes=").and_then(|n| n.parse::<usize>().ok())
            .ok_or("malformed Speedometer byte length")?;
        if bytes > 1024*1024 || bytes != original.len() { return Err("Speedometer byte length mismatch/limit".into()); }
        let value: Value = serde_json::from_str(original).map_err(|_| "malformed Speedometer JSON")?;
        if !result_unique_keys(original) || !speedometer20_schema(&value) { return Err("invalid complete Speedometer 2.0 result schema".into()); }
        captured = Some(original.to_owned());
    }
    Ok(captured)
}

/// A decoded media consumer is accepted only with real device completion, rendered
/// scanout and acknowledged clean host quit; the host separately verifies WAV.
pub fn classify_audio(code:Option<i32>,serial:&str,timed_out:bool,lifecycle:&crate::Lifecycle,display:&crate::display::DisplayEvidence)->Result<crate::Verdict,String> {
    if code!=Some(0) || timed_out || !serial.ends_with('\n') || google_fatal(serial)
        || lifecycle.rejected_event || lifecycle.shutdowns!=["host-qmp-quit"]
        || !display.quit_requested || !display.quit_acknowledged || !display.screenshot_checked {return Err("native audio requires clean device/guest/QMP completion".into());}
    if serial.contains("Audio output is not available for this platform") {return Err("upstream native audio platform is unavailable (negative control)".into());}
    if !serial.contains("AUDIO-CONSUMER owner-guard engine=denied") || !serial.contains("AUDIO-CONSUMER retired stale=denied tokens=nonreused") {return Err("missing actual engine-owner audio guard proof".into());}
    let mut end=false;
    for line in serial.lines() {
        if let Some(fields)=line.strip_prefix("AluminOS: browser-native AUDIO-CONSUMER end ") {
            let value=|key:&str| fields.split_whitespace().find_map(|field|field.strip_prefix(key)?.parse::<u64>().ok());
            if value("frames=").is_some_and(|frames|frames>=12000 && Some(frames)==value("completed=")) && value("nonzero=").is_some_and(|n|n>=20000) {end=true;}
        }
    }
    if !end || !serial.contains("AUDIO-CONSUMER begin worker=") {return Err("native audio consumer data/retirement evidence missing".into());}
    Ok(crate::Verdict::Pass)
}

pub fn classify_audio_lifecycle(serial:&str)->Result<(),String>{
    let mut frames=Vec::new();
    let mut worker=None;
    let mut active=false;
    for line in serial.lines(){
        if let Some(fields)=line.strip_prefix("AluminOS: browser-native AUDIO-CONSUMER begin ") {
            let value=|key:&str|fields.split_whitespace().find_map(|field|field.strip_prefix(key)?.parse::<u64>().ok());
            let current=value("worker=").filter(|id|*id!=0).ok_or("missing native audio worker")?;
            if active || frames.len()>=3 || worker.is_some_and(|id|id!=current)
                || value("rate=")!=Some(48000) || value("channels=")!=Some(2) {
                return Err("audio lifecycle changed worker/output shape or overlapped starts".into());
            }
            worker=Some(current);active=true;
        }
        if let Some(fields)=line.strip_prefix("AluminOS: browser-native AUDIO-CONSUMER end "){
            if !active {return Err("audio lifecycle retired without an active start".into());}
            let value=|key:&str|fields.split_whitespace().find_map(|field|field.strip_prefix(key)?.parse::<u64>().ok());
            let completed=value("completed=").ok_or("missing retired lifecycle frames")?;
            let submitted=value("frames=").ok_or("missing submitted lifecycle frames")?;
            if submitted!=completed {return Err("lifecycle left pending device samples".into());}
            frames.push((submitted,value("nonzero=").ok_or("missing genuine lifecycle samples")?));
            active=false;
        }
    }
    if frames.len()!=3 || active {return Err("missing complete lifecycle pairs".into());}
    let paused=frames[1].0.checked_sub(frames[0].0).ok_or("lifecycle frame counter regressed")?;
    if frames[0].0<24000 || paused<=2400 || paused>=18000
        || frames.windows(2).any(|p|p[1].0<=p[0].0 || p[1].1<=p[0].1)
        || frames[2].0<47000 || frames[2].1<94000 {return Err(format!("incomplete full/replay/pause/drain/resume lifecycle: {frames:?}"));}
    Ok(())
}

/// Source replacement must retire the old stream before a new worker owns
/// the output. Native counters reset only when the next stream is reserved.
pub fn classify_audio_teardown(serial:&str)->Result<(),String>{
    let mut stage=0;
    let mut old_worker=0;
    let mut retired=0;
    for line in serial.lines(){
        let Some(record)=line.strip_prefix("AluminOS: browser-native AUDIO-CONSUMER ") else {continue;};
        let value=|key:&str|record.split_whitespace().find_map(|field|field.strip_prefix(key)?.parse::<u64>().ok());
        if record.starts_with("begin ") {
            let worker=value("worker=").ok_or("missing callback worker")?;
            if worker==0 || value("rate=")!=Some(48000) || value("channels=")!=Some(2) {
                return Err("invalid replacement stream owner or format".into());
            }
            if stage==0 {old_worker=worker;stage=1;}
            else if stage==4 && worker!=old_worker {stage=5;}
            else {return Err("unexpected stream begin during replacement".into());}
        } else if record.starts_with("discard ") {
            if stage!=1 || value("worker=")!=Some(old_worker) || value("pending=")!=Some(1)
                || !value("frames=").is_some_and(|n|(480..18000).contains(&n)) {return Err("replacement did not discard pending old-stream data".into());}
            stage=2;
        } else if record.starts_with("end ") {
            let frames=value("frames=").ok_or("missing stream frames")?;
            if value("completed=")!=Some(frames) {return Err("replacement left pending device data".into());}
            let nonzero=value("nonzero=").ok_or("missing source sample count")?;
            if nonzero==0 || frames.checked_mul(2).is_none_or(|capacity|nonzero>capacity) {
                return Err("invalid replacement source sample count".into());
            }
            if (stage==1 || stage==2) && (480..18000).contains(&frames) {retired=frames;stage=3;}
            else if stage==5 && (24000..35000).contains(&frames) && value("nonzero=").is_some_and(|n|n>=47000) {stage=6;}
            else {return Err("replacement stream did not play the complete source".into());}
        } else if record.starts_with("close ") {
            if stage!=3 || value("worker=")!=Some(old_worker) || value("frames=")!=Some(retired)
                || value("completed=")!=Some(retired) {return Err("old stream was not closed after retirement".into());}
            stage=4;
        }
    }
    if stage!=6 {return Err("incomplete pending-stream replacement lifecycle".into());}
    Ok(())
}

/// Semantic fixture indicator, independently rendered after the native end.
/// The36px native URL row precedes the document; inspect the tile interior.
pub fn audio_ended_raster(bytes:&[u8])->bool {
    let header=b"P6\n1024 768\n255\n";
    if bytes.len()!=header.len()+1024*768*3 || !bytes.starts_with(header){return false;}
    (380..404).all(|y|(84..172).all(|x|{
        let at=header.len()+(y*1024+x)*3;
        bytes[at..at+3]==[32,160,96]
    }))
}

/// Explicit public PlaybackStream discard must complete pending real PCM, then
/// release the diagnostic pin before normal source replacement/replay.
pub fn classify_audio_discard_control(serial:&str)->Result<(),String> {
    classify_audio_teardown(serial)?;
    let mut previous=None;
    for (marker,count) in [("AUDIO-CONTROL discard-request",1),("AUDIO-CONSUMER discard worker=",1),
        ("AUDIO-CONSUMER end frames=",2),("AUDIO-CONTROL discard-resolved",1),("AUDIO-CONTROL released",1),("AUDIO-CONSUMER close worker=",1)] {
        if serial.matches(marker).count()!=count {return Err(format!("missing/duplicate public discard control: {marker}"));}
        let position=serial.find(marker).unwrap();
        if previous.is_some_and(|p|p>=position) {return Err("public discard control completion order".into());}
        previous=Some(position);
    }
    if serial.contains("AUDIO-CONTROL discard-rejected") {return Err("public discard promise rejected".into());}
    Ok(())
}
