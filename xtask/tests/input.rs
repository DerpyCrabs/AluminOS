use std::{fs, process::Command, time::Duration};
use xtask::{
    display::DisplayEvidence,
    input::{self, classify_input, InputEvidence},
    qmp::run_input_qmp,
    Arch, Lifecycle,
};
const SERIAL: &str = "AluminOS: INPUT ready keyboard=1 pointer=1\nAluminOS: INPUT result keys=ab pointer=620,335 window=568,320 size=300x220\nAluminOS: DISPLAY ready width=1024 height=768\nAluminOS: TEST PASS\n";
#[test]
fn input_markers_and_evidence_are_exact_ordered_and_finite() {
    let display = DisplayEvidence {
        screenshot_checked: true,
        quit_requested: true,
        quit_acknowledged: true,
    };
    let evidence = InputEvidence {
        baseline_checked: true,
        commands_acknowledged: 13,
        final_checked: true,
    };
    let lifecycle = Lifecycle {
        shutdowns: vec!["host-qmp-quit".into()],
        rejected_event: false,
    };
    let check = |serial: &str, evidence: &InputEvidence| {
        classify_input(
            Arch::X86_64,
            Some(0),
            serial,
            false,
            &lifecycle,
            &display,
            evidence,
        )
    };
    assert!(check(SERIAL, &evidence).is_ok());
    assert!(input::ready(&format!("{}\n", input::READY)));
    assert!(!input::ready(input::READY));
    for bad in [
        SERIAL.replace(&format!("{}\n", input::READY), ""),
        SERIAL.replace(&format!("{}\n", input::RESULT), ""),
        format!("{}\n{SERIAL}", input::READY),
        format!("{SERIAL}{}\n", input::RESULT),
        SERIAL.replacen(input::READY, input::RESULT, 1),
        SERIAL.replace("keys=ab", "keys=ba"),
        SERIAL.replace(" size=300x220", ""),
        SERIAL.replace("size=300x220", "size=420x300"),
        SERIAL.replace("AluminOS: INPUT ready", "prefix AluminOS: INPUT ready"),
        format!("{SERIAL}FAIL\n"),
        SERIAL.trim_end().into(),
        format!("{SERIAL}AluminOS: INPUT res"),
    ] {
        assert!(check(&bad, &evidence).is_err(), "{bad}");
    }
    for evidence in [
        InputEvidence {
            baseline_checked: false,
            ..evidence
        },
        InputEvidence {
            commands_acknowledged: 12,
            ..evidence
        },
        InputEvidence {
            commands_acknowledged: 14,
            ..evidence
        },
        InputEvidence {
            final_checked: false,
            ..evidence
        },
    ] {
        assert!(check(SERIAL, &evidence).is_err());
    }
    assert!(classify_input(
        Arch::Aarch64,
        Some(0),
        SERIAL,
        false,
        &lifecycle,
        &display,
        &evidence
    )
    .is_ok());
    assert!(classify_input(
        Arch::X86_64,
        Some(0),
        SERIAL,
        true,
        &lifecycle,
        &display,
        &evidence
    )
    .is_err());
    assert!(classify_input(
        Arch::X86_64,
        Some(1),
        SERIAL,
        false,
        &lifecycle,
        &display,
        &evidence
    )
    .is_err());
    assert!(classify_input(
        Arch::X86_64,
        Some(0),
        SERIAL,
        false,
        &Lifecycle::default(),
        &display,
        &evidence
    )
    .is_err());
}

// Synthetic peer and pixels test the host oracle, never count as guest evidence.
const PEER: &str = r#"
import json, socket, sys, time, select
from pathlib import Path
mode, serial = sys.argv[1:3]
address = sys.argv[sys.argv.index('-qmp')+1].removeprefix('unix:').split(',')[0]
ready = 'AluminOS: INPUT ready keyboard=1 pointer=1\n'
result = 'AluminOS: INPUT result keys=ab pointer=620,335 window=568,320 size=300x220\nAluminOS: DISPLAY ready width=1024 height=768\nAluminOS: TEST PASS\n'
def raster(final):
    rows = [bytearray(bytes((24,28,38))*1024) for _ in range(768)]
    x,y = (568,320) if final else (448,240)
    w,h = (300,220) if final else (420,300)
    if final and mode=='unresized-final': w,h=420,300
    for a,b,w,h,c in [(96,112,520,360,(225,231,240)),(96,112,520,36,(60,86,140)),(x,y,w,h,(238,241,246)),(x,y,w,36,(60,86,140)),(x+w-10,y+h-10,8,8,(60,86,140))]:
        for row in rows[b:b+h]: row[a*3:(a+w)*3] = bytes(c)*w
    if final:
        # Deterministic outlined-pointer fixture for the host oracle. The real
        # Desktop tests and guest scanout verify the production arrow itself.
        for dy, pattern in enumerate(['X','XX','XOX','XOOX','XOOOX','XOOOOX','XOOOOOX','XOOOOOOX']):
            for dx, cell in enumerate(pattern):
                color=(0,0,0) if cell=='X' else (255,255,255)
                at=(620+dx)*3; rows[335+dy][at:at+3]=bytes(color)
    return b'P6\n1024 768\n255\n'+b''.join(rows)
def point(x,y):
    return [{'type':'abs','data':{'axis':a,'value':round(p*32767/(n-1))}} for a,p,n in [('x',x,1024),('y',y,768)]]
expected = [point(500,255),[{'type':'btn','data':{'down':True,'button':'left'}}],point(620,335),[{'type':'btn','data':{'down':False,'button':'left'}}]]
expected += [point(984,616),[{'type':'btn','data':{'down':True,'button':'left'}}],point(864,536),[{'type':'btn','data':{'down':False,'button':'left'}}],point(620,335)]
for key in 'ab':
    for down in [True,False]: expected.append([{'type':'key','data':{'down':down,'key':{'type':'qcode','data':key}}}])
with socket.socket(socket.AF_UNIX) as peer:
    peer.connect(address)
    reader=peer.makefile('rb')
    def send(v): peer.sendall(json.dumps(v).encode()+b'\n')
    def read(): return json.loads(reader.readline())
    send({'QMP':{}})
    assert read()=={'execute':'qmp_capabilities','id':'caps'}
    send({'return':{},'id':'caps'})
    assert read()=={'execute':'cont','id':'start'}
    send({'return':{},'id':'start'})
    initial = {'missing':'', 'duplicate':ready+ready, 'order':result+ready, 'fail':ready+'FAIL\n', 'truncated-marker':ready.rstrip(), 'early-result':ready+result}.get(mode,ready)
    Path(serial).write_text(initial)
    count=0
    baseline=False
    while True:
        c=read()
        # Delayed ACK: no subsequent command may be pipelined.
        assert not select.select([peer],[],[],0.02)[0], 'command before prior acknowledgement'
        if c['execute']=='screendump':
            final=c['id'].startswith('input-final-')
            assert final == (count==13)
            assert c['id'].startswith('input-final-' if final else 'input-baseline-')
            data=raster(final)
            if mode=='bad-baseline' and not final: data=raster(True)
            if mode=='stale-final' and final: data=raster(False)
            if mode=='bad-cursor' and final:
                data=bytearray(data); data[-(1024*768*3)+(335*1024+626)*3]=0
            if mode=='truncated-pixels': data=data[:-1]
            Path(c['arguments']['filename']).write_bytes(data)
            baseline=True
        elif c['execute']=='input-send-event':
            assert baseline and count<13
            assert c['id']==f'input-action-{count}'
            assert c['arguments']=={'events':expected[count]}, c
            if mode=='nack':
                send({'error':{'desc':'input rejected'},'id':c['id']}); break
            if mode=='no-ack': time.sleep(5)
            count+=1
            if count==13:
                Path(serial).write_text(ready + (result.rstrip() if mode=='truncated-result' else result))
        elif c['execute']=='quit':
            assert count==13
            send({'event':'SHUTDOWN','data':{'reason':'host-qmp-quit','guest':False}})
            if mode!='quit-no-ack': send({'return':{},'id':c['id']})
            break
        else: raise AssertionError(c)
        if mode=='truncated-qmp': peer.sendall(b'{"return":'); break
        send({'return':{},'id':'wrong' if mode=='bad-id' else c['id']})
"#;

#[test]
fn input_mock_qmp_tracks_commands_acknowledgements_and_both_scanouts() {
    let dir = std::env::temp_dir().join(format!("input-qmp-fixture-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    for mode in [
        "good",
        "missing",
        "duplicate",
        "order",
        "fail",
        "truncated-marker",
        "early-result",
        "nack",
        "no-ack",
        "bad-id",
        "truncated-qmp",
        "bad-baseline",
        "stale-final",
        "unresized-final",
        "bad-cursor",
        "truncated-pixels",
        "truncated-result",
        "quit-no-ack",
    ] {
        let serial = dir.join("serial.log");
        fs::write(&serial, "").unwrap();
        let log = dir.join("qmp.jsonl");
        let outcome = run_input_qmp(
            Arch::X86_64,
            Command::new("python3")
                .args(["-c", PEER, mode])
                .arg(&serial),
            Duration::from_millis(1800),
            &log,
            &serial,
            &dir.join("baseline.ppm"),
            &dir.join("final.ppm"),
        );
        let passed = match outcome {
            Ok((completion, lifecycle, display, input)) => classify_input(
                Arch::X86_64,
                completion.status.code(),
                &fs::read_to_string(&serial).unwrap(),
                completion.timed_out,
                &lifecycle,
                &display,
                &input,
            )
            .is_ok(),
            Err(_) => false,
        };
        assert_eq!(
            passed,
            mode == "good",
            "{mode}: {}",
            fs::read_to_string(&log).unwrap()
        );
        let commands: Vec<serde_json::Value> = fs::read_to_string(&log)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter_map(|v| v.get("host-command").cloned())
            .collect();
        let actions: Vec<_> = commands
            .iter()
            .filter(|v| v["execute"] == "input-send-event")
            .collect();
        if mode == "good" {
            assert_eq!(actions.len(), 13);
        }
        if [
            "missing",
            "duplicate",
            "order",
            "fail",
            "truncated-marker",
            "early-result",
            "bad-baseline",
            "truncated-pixels",
        ]
        .contains(&mode)
        {
            assert!(actions.is_empty(), "{mode}");
        }
        if ["nack", "no-ack"].contains(&mode) {
            assert_eq!(actions.len(), 1, "{mode}");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
