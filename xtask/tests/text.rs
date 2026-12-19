use std::{fs, process::Command, time::Duration};
use xtask::{
    display::DisplayEvidence,
    input::InputEvidence,
    qmp::run_text_qmp,
    text::{self, classify_text, TextEvidence},
    Arch, Lifecycle,
};

fn serial() -> String {
    format!(
        "{}\n{}\n{}\n{}\n{}\nAluminOS: TEST PASS\n",
        text::READY,
        text::PREEDIT,
        text::PINYIN,
        text::RESULT,
        xtask::display::READY
    )
}

#[test]
fn text_classifier_requires_all_phases_and_clean_lifecycle() {
    let serial = serial();
    let evidence = TextEvidence {
        input: InputEvidence {
            baseline_checked: true,
            commands_acknowledged: 46,
            final_checked: true,
        },
        preedit_checked: true,
        pinyin_checked: true,
    };
    let display = DisplayEvidence {
        screenshot_checked: true,
        quit_requested: true,
        quit_acknowledged: true,
    };
    let lifecycle = Lifecycle {
        shutdowns: vec!["host-qmp-quit".into()],
        rejected_event: false,
    };
    let check = |s: &str, e: &TextEvidence| {
        classify_text(Arch::X86_64, Some(0), s, false, &lifecycle, &display, e)
    };
    assert!(check(&serial, &evidence).is_ok());
    assert!(text::ready(&format!("{}\n", text::READY)));
    assert!(!text::ready(text::READY));
    for marker in [
        text::READY,
        text::PREEDIT,
        text::PINYIN,
        text::RESULT,
        xtask::display::READY,
        "AluminOS: TEST PASS",
    ] {
        assert!(check(&serial.replace(&format!("{marker}\n"), ""), &evidence).is_err());
        assert!(check(&format!("{serial}{marker}\n"), &evidence).is_err());
    }
    for bad in [
        serial.replace("café", "cafe"),
        serial.replace(text::PREEDIT, text::RESULT),
        format!("{serial}FAIL\n"),
        serial.trim_end().into(),
        format!("{serial}AluminOS: TEXT res"),
    ] {
        assert!(check(&bad, &evidence).is_err());
    }
    for e in [
        TextEvidence { pinyin_checked: false, ..evidence },
        TextEvidence {
            preedit_checked: false,
            ..evidence
        },
        TextEvidence {
            input: InputEvidence {
                baseline_checked: false,
                ..evidence.input
            },
            ..evidence
        },
        TextEvidence {
            input: InputEvidence {
                final_checked: false,
                ..evidence.input
            },
            ..evidence
        },
        TextEvidence {
            input: InputEvidence {
                commands_acknowledged: 45,
                ..evidence.input
            },
            ..evidence
        },
        TextEvidence {
            input: InputEvidence {
                commands_acknowledged: 47,
                ..evidence.input
            },
            ..evidence
        },
    ] {
        assert!(check(&serial, &e).is_err());
    }
    for (arch, code, timeout, life, disp) in [
        (Arch::Aarch64, Some(0), false, &lifecycle, display),
        (Arch::X86_64, Some(1), false, &lifecycle, display),
        (Arch::X86_64, Some(0), true, &lifecycle, display),
        (Arch::X86_64, Some(0), false, &Lifecycle::default(), display),
        (
            Arch::X86_64,
            Some(0),
            false,
            &lifecycle,
            DisplayEvidence {
                quit_acknowledged: false,
                ..display
            },
        ),
    ] {
        assert!(classify_text(arch, code, &serial, timeout, life, &disp, &evidence).is_err());
    }
}

// Deliberately synthetic ink exercises rejection/gating, NEVER guest evidence or a font golden.
const PEER: &str = r#"
import json, socket, sys, time, select
from pathlib import Path
mode, serial = sys.argv[1:3]
address = sys.argv[sys.argv.index('-qmp')+1].removeprefix('unix:').split(',')[0]
ready = 'AluminOS: TEXT ready editors=2\n'
preedit = 'AluminOS: TEXT preedit=acute text=caf\n'
pinyin = 'AluminOS: TEXT preedit=pinyin spelling=nihao\n'
result = 'AluminOS: TEXT result source=café 你好 destination=café 你好 composition=system clipboard=system\nAluminOS: DISPLAY ready width=1024 height=768\nAluminOS: TEST PASS\n'
def raster(phase):
    rows = [bytearray(bytes((24,28,38))*1024) for _ in range(768)]
    def rect(x,y,w,h,c):
        for row in rows[y:y+h]: row[x*3:(x+w)*3] = bytes(c)*w
    windows=[(96,112,520,360,(225,231,240)),(448,240,420,300,(238,241,246))]
    if phase in ('preedit','pinyin'): windows.reverse()
    for x,y,w,h,c in windows:
        rect(x,y,w,h,c); rect(x,y,w,36,(60,86,140))
    if phase!='baseline':
        if phase=='final': rect(97,148,55,30,(164,193,235))
        rect(99,155,8,12,(20,24,32))
        if phase in ('preedit','pinyin'): rect(130,173,9,1,(40,80,200))
        if phase=='final':
            rect(451,283,8,12,(20,24,32)); rect(503,276,2,30,(0,0,0))
        x,y = (160,180) if phase in ('preedit','pinyin') else (700,310)
        arrow=['X','XX','XOX','XOOX','XOOOX','XOOOOX','XOOOOOX','XOOOOOOX',
               'XOOOOOOOX','XOOOOOOOOX','XOOOOOOOOOX','XOOOOOOOOOOX','XOOOOOOOOOOOX',
               'XOOOOOOOOOOOOX','XOOOOXXXXXXXXXX','XOOOXOOX','XOOX XOOX','XOX  XOOX',
               'XX    XOOX','X     XOOX','       XOOX','       XOOX','        XX','']
        for dy,row in enumerate(arrow):
            for dx,cell in enumerate(row):
                if cell in 'XO': rect(x+dx,y+dy,1,1,(0,0,0) if cell=='X' else (255,255,255))
    for j,(x,y) in enumerate([(99,200),(451,328)]):
        if phase in ('preedit','pinyin') and j==1: continue
        rect(x,y,12,8,(20,100,60) if phase in ('pinyin','final') else (40,80,180))
    return b'P6\n1024 768\n255\n'+b''.join(rows)
def point(x,y):
    return [{'type':'abs','data':{'axis':a,'value':round(p*32767/(n-1))}} for a,p,n in [('x',x,1024),('y',y,768)]]
def btn(down): return [{'type':'btn','data':{'down':down,'button':'left'}}]
def key(k,down): return [{'type':'key','data':{'down':down,'key':{'type':'qcode','data':k}}}]
expected=[point(160,180),btn(True),btn(False)]
for k in 'caf': expected += [key(k,True),key(k,False)]
expected += [key('alt',True),key('apostrophe',True),key('apostrophe',False),key('alt',False),key('e',True),key('e',False)]
expected += [key('spc',True),key('spc',False),key('ctrl',True),key('spc',True),key('spc',False),key('ctrl',False)]
for k in 'nihao': expected += [key(k,True),key(k,False)]
expected += [key('spc',True),key('spc',False),key('ctrl',True),key('a',True),key('a',False),key('c',True),key('c',False),key('ctrl',False),point(700,310),btn(True),btn(False),key('ctrl',True),key('v',True),key('v',False),key('ctrl',False)]
with socket.socket(socket.AF_UNIX) as peer:
    peer.connect(address); reader=peer.makefile('rb')
    def send(v): peer.sendall(json.dumps(v).encode()+b'\n')
    def read(): return json.loads(reader.readline())
    send({'QMP':{}})
    assert read()=={'execute':'qmp_capabilities','id':'caps'}
    send({'return':{},'id':'caps'})
    assert read()=={'execute':'cont','id':'start'}
    send({'return':{},'id':'start'})
    Path(serial).write_text(ready + (preedit+pinyin+result if mode=='early-result' else ready if mode=='duplicate' else ''))
    count=0; captures=[]
    while True:
        c=read()
        assert not select.select([peer],[],[],0.02)[0], 'pipelined before ACK'
        if c['execute']=='screendump':
            phase=c['id'].removeprefix('text-')
            assert (phase,count)==[('baseline',0),('preedit',13),('pinyin',31),('final',46)][len(captures)]
            captures.append(phase)
            data=raster('baseline' if (mode=='stale-preedit' and phase=='preedit') or (mode=='stale-pinyin' and phase=='pinyin') else phase)
            Path(c['arguments']['filename']).write_bytes(data)
        elif c['execute']=='input-send-event':
            assert captures and (count<13 or 'preedit' in captures) and (count<31 or 'pinyin' in captures)
            assert c['id']==f'text-action-{count}' and c['arguments']=={'events':expected[count]}, c
            if mode=='nack': send({'error':{'desc':'rejected'},'id':c['id']}); break
            if mode=='no-ack': time.sleep(20)
            count+=1
            if count==11: Path(serial).write_text(ready+preedit)
            if count==13 and mode=='duplicate-preedit': Path(serial).write_text(ready+preedit+preedit)
            if count==30: Path(serial).write_text(ready+preedit+pinyin)
            if count==46: Path(serial).write_text(ready+preedit+pinyin+result)
        elif c['execute']=='quit':
            assert count==46 and captures==['baseline','preedit','pinyin','final']
            send({'event':'SHUTDOWN','data':{'reason':'host-qmp-quit','guest':False}})
            if mode!='quit-no-ack': send({'return':{},'id':c['id']})
            break
        else: raise AssertionError(c)
        send({'return':{},'id':c['id']})
        if c['execute']=='input-send-event' and count==13:
            assert not select.select([peer],[],[],0.03)[0], 'missing ACK pacing'
"#;

#[test]
fn text_mock_qmp_gates_four_captures_and_46_acknowledgements() {
    let dir = std::env::temp_dir().join(format!("text-qmp-fixture-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    for mode in [
        "good",
        "early-result",
        "duplicate",
        "duplicate-preedit",
        "stale-preedit",
        "stale-pinyin",
        "nack",
        "no-ack",
        "quit-no-ack",
    ] {
        let serial = dir.join("serial.log");
        fs::write(&serial, "").unwrap();
        let log = dir.join("qmp.jsonl");
        let outcome = run_text_qmp(
            Arch::X86_64,
            Command::new("python3")
                .args(["-c", PEER, mode])
                .arg(&serial),
            // Four full raster checks share this deadline with the paced input sequence.
            Duration::from_secs(if mode == "no-ack" { 2 } else { 30 }),
            &log,
            &serial,
            &dir.join("baseline.ppm"),
            &dir.join("preedit.ppm"),
            &dir.join("final.ppm"),
        );
        let passed = match &outcome {
            Ok((c, l, d, t)) => classify_text(
                Arch::X86_64,
                c.status.code(),
                &fs::read_to_string(&serial).unwrap(),
                c.timed_out,
                l,
                d,
                t,
            )
            .is_ok(),
            Err(_) => false,
        };
        assert_eq!(
            passed,
            mode == "good",
            "{mode}: {}",
            outcome
                .as_ref()
                .err()
                .map(ToString::to_string)
                .unwrap_or_default()
        );
        let commands: Vec<serde_json::Value> = fs::read_to_string(&log)
            .unwrap()
            .lines()
            .filter_map(|s| serde_json::from_str::<serde_json::Value>(s).ok())
            .filter_map(|v| v.get("host-command").cloned())
            .collect();
        let actions = commands
            .iter()
            .filter(|v| v["execute"] == "input-send-event")
            .count();
        match mode {
            "early-result" | "duplicate" => assert_eq!(actions, 0),
            "nack" | "no-ack" => assert_eq!(actions, 1),
            "duplicate-preedit" | "stale-preedit" => assert_eq!(actions, 13),
            "stale-pinyin" => assert_eq!(actions, 31),
            _ => assert_eq!(actions, 46),
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn text_pixel_checker_rejects_wrong_geometry_empty_ink_and_phase_decorations() {
    let source = format!(
        "ns={{'__name__':'parser'}}\nexec({},ns)\nparse=ns['parse']\n{}\n{}\n{}",
        serde_json::to_string(include_str!("../../scripts/test-display.py")).unwrap(),
        include_str!("../../scripts/test-text.py")
            .split("if __name__ == '__main__':")
            .next()
            .unwrap(),
        PEER.split("with socket.socket").next().unwrap(),
        r#"
for phase in ['baseline','preedit','pinyin','final']:
    original = raster(phase)
    verify(original,phase)
    mutations=[(0,0,(0,0,0)),(96,112,(24,28,38)),(867,539,(24,28,38))]
    if phase=='preedit': mutations += [(166,190,(225,231,240))]
    if phase=='final': mutations += [(706,320,(238,241,246))]
    for x,y,color in mutations:
        bad=bytearray(original); offset=len(bad)-1024*768*3+(y*1024+x)*3
        bad[offset:offset+3]=bytes(color)
        try: verify(bad,phase)
        except ValueError: pass
        else: raise AssertionError((phase,x,y))
    if phase!='baseline':
        try: verify(raster('baseline'),phase)
        except ValueError: pass
        else: raise AssertionError('empty phase accepted')
for color in [(20,24,32),(164,193,235),(40,80,200),(0,0,0)]:
    phase='preedit' if color==(40,80,200) else 'final'
    bad=bytearray(raster(phase)); start=len(bad)-1024*768*3
    for i in range(start,len(bad),3):
        if tuple(bad[i:i+3])==color: bad[i:i+3]=bytes((225,231,240) if phase=='preedit' or ((i-start)//3)%1024<400 else (238,241,246))
    try: verify(bad,phase)
    except ValueError: pass
    else: raise AssertionError(('missing decoration/ink',color))
"#,
    );
    let status = Command::new("python3")
        .args([
            "-c",
            &source,
            "checker",
            "/unused",
            "-qmp",
            "unix:/unused,server=off",
        ])
        .status()
        .unwrap();
    assert!(status.success());
}
