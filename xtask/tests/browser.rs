use xtask::{browser::{self,Action,Sequence},display::DisplayEvidence,text::TextEvidence,input::InputEvidence,Arch,Lifecycle};
#[test]
fn persistent_profile_acceptance_is_not_a_google_diagnostic() {
    use xtask::ImageCase;
    assert!(ImageCase::BrowserExt4.is_diagnostic_browser()); // Shared QMP pump.
    assert!(!browser::needs_diagnostic_notice(ImageCase::BrowserExt4));
    for case in [ImageCase::BrowserGoogle, ImageCase::BrowserVideo,
        ImageCase::BrowserDesktopMedia, ImageCase::BrowserSpeedometer] {
        assert!(browser::needs_diagnostic_notice(case));
    }
}
fn serial()->String {format!("{}\n{}\nAluminOS: browser-response id=1 headers=200 fields=5\nAluminOS: browser-response id=1 bytes=2123\nAluminOS: browser-response id=1 finish=0\nAluminOS: browser-native preedit=nihao presented\nAluminOS: browser-native url text=你好 presented\nAluminOS: browser-native url latin-edit=browserx presented\nAluminOS: browser-native url navigate=https://aluminos.test/browser accepted\nAluminOS: browser-response id=3 headers=200 fields=5\nAluminOS: browser-response id=3 bytes=2123\nAluminOS: browser-response id=3 finish=0\n",browser::REUSE,browser::READY)}
#[test]
fn arm_startup_scope_requires_real_response_raster_and_quit() {
 let s=serial(); let s=s.split("AluminOS: browser-native").next().unwrap();
 let nonce="0123456789abcdef0123456789abcdef";
 let server=format!("GET /browser host=aluminos.test nonce={nonce}\nBROWSER RESPONSE 200 nonce={nonce}\n");
 assert!(browser::verify_startup_https(s,&server,nonce).is_ok());
 assert!(browser::verify_startup_https(s,&server.repeat(2),nonce).is_err());
 assert!(browser::verify_https(s,&server,nonce).is_err()); // No navigation claim.
 let e=TextEvidence{input:InputEvidence{baseline_checked:true,..Default::default()},..Default::default()};
 let d=DisplayEvidence{screenshot_checked:true,quit_requested:true,quit_acknowledged:true};
 let life=Lifecycle{shutdowns:vec!["host-qmp-quit".into()],rejected_event:false};
 assert!(browser::classify_startup(Some(0),s,false,&life,&d,&e).is_ok());
 for bit in 0..6 {
  let(mut e,mut d,mut life)=(e,d,Lifecycle{shutdowns:life.shutdowns.clone(),rejected_event:life.rejected_event});
  match bit {0=>e.input.baseline_checked=false,1=>d.screenshot_checked=false,
   2=>d.quit_acknowledged=false,3=>life.rejected_event=true,
   4=>life.shutdowns=vec!["guest-shutdown".into()],_=>e.input.commands_acknowledged=1};
  assert!(browser::classify_startup(Some(0),s,false,&life,&d,&e).is_err());
 }
 assert!(browser::classify_startup(Some(0),s,true,&life,&d,&e).is_err());
}
#[test]
fn browser_acceptance_requires_exact_network_and_complete_lifecycle() {
 let s=serial(); let nonce="0123456789abcdef0123456789abcdef";
 let server=format!("GET /browser host=aluminos.test nonce={nonce}\nBROWSER RESPONSE 200 nonce={nonce}\n").repeat(2);
 assert!(browser::verify_https(&s,&server,nonce).is_ok());
 for bad in [server.replace("/browser","/aluminos"),server.replace(nonce,"wrong"),format!("{server}{server}")] {assert!(browser::verify_https(&s,&bad,nonce).is_err());}
 for bad in [s.replace(&format!("{}\n",browser::REUSE),""),s.replace("cycles=16","cycles=15"),format!("{}\n{s}",browser::REUSE),s.replace("headers=200","headers=400"),s.replace("finish=0","finish=1"),format!("{s}{}\n",browser::READY),format!("{s}AluminOS: BROWSER fatal\n"),s.replace("bytes=2123\n","bytes=0\n")] {assert!(browser::ready(&bad).is_err());}
 assert!(!browser::ready(s.trim_end()).unwrap());
 let e=TextEvidence{input:InputEvidence{baseline_checked:true,final_checked:true,commands_acknowledged:108},preedit_checked:true,pinyin_checked:true};
 let d=DisplayEvidence{screenshot_checked:true,quit_requested:true,quit_acknowledged:true};
 let life=Lifecycle{shutdowns:vec!["host-qmp-quit".into()],rejected_event:false};
 assert!(browser::classify(Arch::X86_64,Some(0),&s,false,&life,&d,&e).is_ok());
 for bit in 0..9 {let(mut e,mut d)=(e,d);let(mut code,mut timeout)=(Some(0),false);
 match bit {0=>e.input.baseline_checked=false,1=>e.preedit_checked=false,2=>e.input.final_checked=false,3=>e.input.commands_acknowledged=107,4=>d.screenshot_checked=false,5=>d.quit_acknowledged=false,6=>code=Some(35),7=>e.pinyin_checked=false,_=>timeout=true};
 assert!(browser::classify(Arch::X86_64,code,&s,timeout,&life,&d,&e).is_err());}
}
#[test]
fn navigation_uses_post_submit_response_identity() {
 let s=serial();
 let extra="AluminOS: browser-response id=2 headers=400 fields=5\r\nAluminOS: browser-response id=2 bytes=343\r\nAluminOS: browser-response id=2 finish=0\r\n";
 let s=s.replace("AluminOS: browser-native url navigate=",&format!("{extra}AluminOS: browser-native url navigate="));
 assert!(browser::navigated(&s));
 assert!(browser::navigated(&s.replace("\n","\r\n")));
 for bad in [s.replace("id=3 headers=200","id=3 headers=400"),s.replace("id=3 finish=0","id=4 finish=0"),s.replace("id=3 bytes=2123","id=3 bytes=0"),s.replace("url navigate=https://aluminos.test/browser accepted","url navigation queued")] {
  assert!(!browser::navigated(&bad));
 }
 assert!(!browser::advance(&s.replace("url text=你好 presented","url text=nihao presented"),90));
 assert!(!browser::advance(&s.replace("url latin-edit=browserx presented","url latin-edit=queued"),104));
}
#[test]
fn pinyin_capture_requires_complete_presented_snapshot() {
 assert!(!browser::pinyin_presented("AluminOS: browser-native preedit=nih presented\n"));
 assert!(!browser::pinyin_presented("AluminOS: browser-native preedit=nihao presented"));
 assert!(!browser::pinyin_presented("AluminOS: browser-native preedit=nihao queued\n"));
 assert!(browser::pinyin_presented("AluminOS: browser-native preedit=nihao presented\r\n"));
}
#[test]
fn sequence_requires_all_acks_and_preedit_before_commit() {
 let mut q=Sequence::default();
 assert_eq!(q.next().unwrap(),Action::Capture("baseline"));assert!(q.next().is_err());
 q.acknowledge("browser-baseline",false).unwrap();assert_eq!(q.next().unwrap(),Action::Capture("baseline"));
 q.acknowledge("browser-baseline",true).unwrap();
 for i in 0..108 {
  if i==66 {assert_eq!(q.next().unwrap(),Action::Capture("edited"));q.acknowledge("browser-edited",true).unwrap();}
  if i==90 {assert_eq!(q.next().unwrap(),Action::Capture("chrome"));q.acknowledge("browser-chrome",true).unwrap();}
  if i==3 {assert_eq!(q.next().unwrap(),Action::Capture("source-focus"));q.acknowledge("browser-source-focus",true).unwrap();}
  if i==33 {assert_eq!(q.next().unwrap(),Action::Capture("pinyin"));q.acknowledge("browser-pinyin",false).unwrap();assert_eq!(q.next().unwrap(),Action::Capture("pinyin"));q.acknowledge("browser-pinyin",true).unwrap();}
  if i==43 {assert_eq!(q.next().unwrap(),Action::Capture("preedit"));q.acknowledge("browser-preedit",false).unwrap();assert_eq!(q.next().unwrap(),Action::Capture("preedit"));q.acknowledge("browser-preedit",true).unwrap();}
  if i==62 {assert_eq!(q.next().unwrap(),Action::Capture("resized"));q.acknowledge("browser-resized",false).unwrap();assert_eq!(q.next().unwrap(),Action::Capture("resized"));q.acknowledge("browser-resized",true).unwrap();}
  if i==54 {assert_eq!(q.next().unwrap(),Action::Capture("focus"));q.acknowledge("browser-focus",false).unwrap();assert_eq!(q.next().unwrap(),Action::Capture("focus"));q.acknowledge("browser-focus",true).unwrap();}
  assert_eq!(q.next().unwrap(),Action::Input(i));q.acknowledge(&format!("browser-action-{i}"),false).unwrap();
 }
 assert_eq!(q.next().unwrap(),Action::Capture("final"));q.acknowledge("browser-final",true).unwrap();
 assert_eq!(q.next().unwrap(),Action::Quit);
 let mut q=Sequence::default();q.next().unwrap();assert!(q.acknowledge("browser-action-0",true).is_err());
}

// Independent peer compares actual wire events, never reuses production command().
const PEER:&str=r#"
import json,socket,sys,select,time
from pathlib import Path
mode,serial=sys.argv[1:3]
address=sys.argv[sys.argv.index('-qmp')+1].removeprefix('unix:').split(',')[0]
def point(x,y):return [{'type':'abs','data':{'axis':a,'value':round(p*32767/(n-1))}} for a,p,n in [('x',x,1024),('y',y,768)]]
def btn(d):return [{'type':'btn','data':{'down':d,'button':'left'}}]
def key(k,d):return [{'type':'key','data':{'down':d,'key':{'type':'qcode','data':k}}}]
expected=[point(100,330),btn(True),btn(False)]
for k in ['v','z']:expected += [key('ctrl',True),key(k,True),key(k,False),key('ctrl',False)]
for k in 'xcaf':expected += [key(k,True),key(k,False)]
expected += [key('ctrl',True),key('spc',True),key('spc',False),key('ctrl',False)]
for k in 'nihao':expected += [key(k,True),key(k,False)]
expected += [key('esc',True),key('esc',False),key('ctrl',True),key('spc',True),key('spc',False),key('ctrl',False)]
expected += [key('alt',True),key('apostrophe',True),key('apostrophe',False),key('alt',False),key('e',True),key('e',False),key('ctrl',True),key('a',True),key('a',False),key('c',True),key('c',False),key('ctrl',False),point(550,330),btn(True),btn(False),key('ctrl',True),key('v',True),key('v',False),key('ctrl',False)]
expected += [point(988,732),btn(True),point(868,632),btn(False),point(868,632),btn(True),point(988,732),btn(False)]
expected += [key('ctrl',True),key('l',True),key('l',False),key('ctrl',False)]
expected += [key('ctrl',True),key('c',True),key('c',False),key('ctrl',False)]
expected += [key('ctrl',True),key('spc',True),key('spc',False),key('ctrl',False)]
for k in 'nihao':expected += [key(k,True),key(k,False)]
expected += [key('spc',True),key('spc',False),key('ctrl',True),key('a',True),key('a',False),key('v',True),key('v',False),key('ctrl',False)]
expected += [key('ctrl',True),key('spc',True),key('spc',False),key('ctrl',False)]
for k in ['end','x','backspace','ret']:expected += [key(k,True),key(k,False)]
def raster(phase):
 # Synthetic test raster is deliberately not runtime evidence.
 data=bytearray(bytes((244,246,251))*1024*768)
 def rect(x,y,w,h,c):
  for yy in range(y,y+h):data[(yy*1024+x)*3:(yy*1024+x+w)*3]=bytes(c)*w
 rect(0,0,1,1,(24,28,38));rect(40,40,1,1,(60,86,140));rect(80,160,1,1,(220,238,255))
 rect(940,710,1,1,(117,96,199))
 if phase=='resized':
  rect(820,610,1,1,(32,160,144));rect(880,620,1,1,(24,28,38));rect(950,700,1,1,(24,28,38))
 for x in [76,520]:rect(x,310,120,50,(255,255,255))
 rect(80,450,1,1,(199,238,212) if phase in ('edited','chrome','resized') else (255,214,231) if phase=='focus' else (230,214,255) if phase=='source-focus' else (255,240,194))
 if phase in ('preedit','pinyin'):rect(110,344,60 if phase=='pinyin' else 10,1,(40,80,180))
 if phase in ('edited','chrome'):
  for x in [76,520]:rect(x,320,10,10,(20,24,32))
 if phase=='chrome':
  rect(80,38,320,24,(255,255,255));rect(80,40,10,10,(20,24,32))
 if phase in ('source-focus','focus'):
  px,py=(100,330) if phase=='source-focus' else (550,330)
  arrow=['X','XX','XOX','XOOX','XOOOX','XOOOOX','XOOOOOX','XOOOOOOX',
         'XOOOOOOOX','XOOOOOOOOX','XOOOOOOOOOX','XOOOOOOOOOOX','XOOOOOOOOOOOX',
         'XOOOOOOOOOOOOX','XOOOOXXXXXXXXXX','XOOOXOOX','XOOX XOOX','XOX  XOOX',
         'XX    XOOX','X     XOOX','       XOOX','       XOOX','        XX','']
  for dy,row in enumerate(arrow):
   for dx,cell in enumerate(row):
    if cell in 'XO':rect(px+dx,py+dy,1,1,(0,0,0) if cell=='X' else (255,255,255))
 return b'P6\n1024 768\n255\n'+data
with socket.socket(socket.AF_UNIX) as p:
 p.connect(address);f=p.makefile('rb')
 def send(v):p.sendall(json.dumps(v).encode()+b'\n')
 def read():return json.loads(f.readline())
 send({'QMP':{}});assert read()['id']=='caps';send({'return':{},'id':'caps'});assert read()['id']=='start';send({'return':{},'id':'start'})
 Path(serial).write_text('AluminOS: OWNED-VA cycles=16 address-reuse=verified guards=inspected\nAluminOS: BROWSER entry-result=0 startup=ready\nAluminOS: browser-response id=1 headers=200 fields=5\nAluminOS: browser-response id=1 bytes=2123\nAluminOS: browser-response id=1 finish=0\n')
 count=0;captures=[]
 while True:
  c=read();assert not select.select([p],[],[],0.01)[0]
  if c['execute']=='screendump':
   phase=c['id'].removeprefix('browser-')
   assert (phase,count)==[('baseline',0),('source-focus',3),('pinyin',33),('preedit',43),('focus',54),('resized',62),('edited',66),('chrome',90),('final',108)][len(captures)]
   captures.append(phase);Path(c['arguments']['filename']).write_bytes(raster(phase))
  elif c['execute']=='input-send-event':
   assert c['id']==f'browser-action-{count}' and c['arguments']=={'events':expected[count]},c
   if mode=='nack':send({'error':{'desc':'no'},'id':c['id']});break
   if mode=='wrong-ack':send({'return':{},'id':'browser-action-37'});break
   count+=1
   if count==33:
    with open(serial,'a') as log:log.write('AluminOS: browser-native preedit=nihao presented\n')
   if count==90:
    with open(serial,'a') as log:log.write('AluminOS: browser-native url text=你好 presented\n')
   if count==104:
    with open(serial,'a') as log:log.write('AluminOS: browser-native url latin-edit=browserx presented\n')
   if count==108:
    with open(serial,'a') as log:log.write('AluminOS: browser-native url navigate=https://aluminos.test/browser accepted\nAluminOS: browser-response id=3 headers=200 fields=5\nAluminOS: browser-response id=3 bytes=2123\nAluminOS: browser-response id=3 finish=0\n')
  elif c['execute']=='quit':
   assert count==108 and captures==['baseline','source-focus','pinyin','preedit','focus','resized','edited','chrome','final']
   send({'event':'SHUTDOWN','data':{'guest':False,'reason':'host-qmp-quit'}})
   if mode!='no-quit-ack':send({'return':{},'id':c['id']})
   break
  else:raise AssertionError(c)
  send({'return':{},'id':c['id']})
"#;
#[test]
fn actual_qmp_pump_enforces_browser_wire_order_and_teardown() {
 use std::{fs,process::Command,time::Duration};
 let dir=std::env::temp_dir().join(format!("browser-qmp-{}",std::process::id()));fs::create_dir_all(&dir).unwrap();
 for mode in ["good","nack","wrong-ack","no-quit-ack"] {
 let serial=dir.join("serial");fs::write(&serial,"").unwrap();
 let result=xtask::qmp::run_browser_qmp(Arch::X86_64,Command::new("python3").args(["-c",PEER,mode]).arg(&serial),Duration::from_secs(40),&dir.join("qmp"),&serial,&dir.join("baseline"),&dir.join("preedit"),&dir.join("final"));
 let passed=match result {Ok((c,l,d,e))=>browser::classify(Arch::X86_64,c.status.code(),&fs::read_to_string(serial).unwrap(),c.timed_out,&l,&d,&e).is_ok(),Err(_)=>false};
 assert_eq!(passed,mode=="good","{mode}");
 }
 fs::remove_dir_all(dir).unwrap();
}

#[test]
fn browser_raster_rejects_stale_phases_and_missing_pixels() {
 let source=format!("ns={{'__name__':'parser'}}\nexec({},ns)\nparse=ns['parse'];pixel=ns['pixel']\n{}\n{}\n{}",
 serde_json::to_string(include_str!("../../scripts/test-display.py")).unwrap(),
 include_str!("../../scripts/test-browser.py").split("if __name__=='__main__':").next().unwrap(),
 PEER.split("with socket.socket").next().unwrap(),r#"
for phase in ['baseline','source-focus','pinyin','preedit','focus','resized','edited','chrome','final']:
 data=raster(phase);verify(data,phase)
 if phase=='pinyin':
  try:verify(raster('preedit'),phase)
  except ValueError:pass
  else:raise AssertionError('acute substituted for pinyin')
 for bad in [data[:-1], data+b'x', raster('edited' if phase not in ('edited','chrome','resized') else 'baseline')]:
  try:verify(bad,phase)
  except ValueError:pass
  else:raise AssertionError(('stale/malformed accepted',phase))
 for color in ([(32,160,144)] if phase=='resized' else [(40,80,180)] if phase in ('preedit','pinyin') else [(199,238,212),(20,24,32)] if phase in ('edited','chrome') else [(60,86,140)]):
  bad=bytearray(data);start=len(bad)-1024*768*3
  for i in range(start,len(bad),3):
   if tuple(bad[i:i+3])==color:bad[i:i+3]=bytes((255,255,255))
  try:verify(bad,phase)
  except ValueError:pass
  else:raise AssertionError(('missing pixels accepted',phase,color))
"#);
 assert!(std::process::Command::new("python3").args(["-c",&source,"checker","unused","-qmp","unix:/unused,server=off"]).status().unwrap().success());
}

#[test]
fn browser_clock_preserves_continuity_and_exact_input() {
 let mut s=String::from("{\"host-command\":{\"execute\":\"cont\",\"id\":\"start\"}}\n{\"event\":\"RESUME\"}\n{\"return\":{},\"id\":\"start\"}\n");
 for i in 0..108 {s.push_str(&format!("{}\n{}\n",serde_json::json!({"host-command":browser::command(i).unwrap()}),serde_json::json!({"return":{},"id":format!("browser-action-{i}")})));}
 assert!(xtask::network::verify_qmp_clock(&s).is_err());
 assert!(browser::verify_qmp_clock(&s).is_ok());
 for bad in [s.replace("3203","3204"),s.replace("browser-action-37","browser-action-36"),s.replace("\"return\":{}","\"error\":{}"),format!("{s}{{\"event\":\"STOP\"}}\n"),format!("{s}{{\"event\":\"RESET\"}}\n"),format!("{s}{{\"event\":\"RESUME\"}}\n")] {assert!(browser::verify_qmp_clock(&bad).is_err());}
 if let Ok(path)=std::env::var("BROWSER_CLOCK_TRANSCRIPT") {let real=std::fs::read_to_string(path).unwrap();assert!(xtask::network::verify_qmp_clock(&real).is_err());browser::verify_qmp_clock(&real).unwrap();}
}

#[test]
fn audio_lifecycle_requires_actual_midstream_pause_and_complete_retirement() {
    let mut serial=String::new();
    for (frames,nonzero) in [(24960,47920),(34560,67088),(49920,95840)] {
        serial.push_str(&format!("AluminOS: browser-native AUDIO-CONSUMER begin worker=20 rate=48000 channels=2\nAluminOS: browser-native AUDIO-CONSUMER end frames={frames} completed={frames} nonzero={nonzero}\n"));
    }
    assert!(xtask::browser::classify_audio_lifecycle(&serial).is_ok());
    for bad in [
        serial.lines().take(2).collect::<Vec<_>>().join("\n"),
        serial.replace("completed=34560","completed=34080"),
        serial.replace("frames=34560 completed=34560","frames=49440 completed=49440"),
        serial.replace("nonzero=95840","nonzero=80000"),
    ] {assert!(xtask::browser::classify_audio_lifecycle(&bad).is_err());}
    let lines=serial.lines().collect::<Vec<_>>();
    for bad in [
        serial.replacen("worker=20","worker=21",1),
        [lines[0],lines[2],lines[1],lines[3],lines[4],lines[5]].join("\n"),
        [lines[1],lines[0],lines[2],lines[3],lines[4],lines[5]].join("\n"),
        serial.replacen("rate=48000","rate=44100",1),
        serial.replace("frames=24960 completed=24960","frames=18446744073709551615 completed=18446744073709551615"),
        serial.replace("nonzero=67088","nonzero=96000"),
    ] {assert!(xtask::browser::classify_audio_lifecycle(&bad).is_err(),"accepted wrong owner/order/output shape: {bad}");}
    if let Ok(path)=std::env::var("BROWSER_AUDIO_LIFECYCLE_SERIAL") {
        xtask::browser::classify_audio_lifecycle(&std::fs::read_to_string(path).unwrap()).unwrap();
    }
}

#[test]
fn audio_source_replacement_requires_retirement_close_and_new_worker() {
    let serial=[
        "begin worker=20 rate=48000 channels=2",
        "discard worker=20 pending=1 frames=9600",
        "end frames=9600 completed=9600 nonzero=19000",
        "close worker=20 frames=9600 completed=9600",
        "begin worker=24 rate=48000 channels=2",
        "end frames=24480 completed=24480 nonzero=47920",
    ].map(|s|format!("AluminOS: browser-native AUDIO-CONSUMER {s}\n")).concat();
    assert!(xtask::browser::classify_audio_teardown(&serial).is_ok());
    let drained=serial.lines().filter(|s|!s.contains("discard worker")).collect::<Vec<_>>().join("\n");
    assert!(xtask::browser::classify_audio_teardown(&drained).is_ok());
    for bad in [
        serial.replace("worker=20", "worker=0"),
        serial.replace("worker=24", "worker=0"),
        serial.replace(" rate=48000", ""),
        serial.replace("rate=48000", "rate=44100"),
        serial.replace("channels=2", "channels=1"),
        serial.replace("nonzero=19000", "nonzero=0"),
        serial.replace("nonzero=19000", "nonzero=19201"),
        serial.replace("nonzero=47920", "nonzero=48961"),
        serial.replace("pending=1","pending=0"),
        serial.replace("completed=9600","completed=9120"),
        serial.lines().filter(|s|!s.contains("close worker")).collect::<Vec<_>>().join("\n"),
        serial.replace("worker=24","worker=20"),
        serial.replace("nonzero=47920","nonzero=30000"),
        serial.replace("frames=24480 completed=24480","frames=48960 completed=48960"),
    ] {assert!(xtask::browser::classify_audio_teardown(&bad).is_err());}
    if let Ok(path)=std::env::var("BROWSER_AUDIO_TEARDOWN_SERIAL") {
        xtask::browser::classify_audio_teardown(&std::fs::read_to_string(path).unwrap()).unwrap();
    }
}

#[test]
fn audio_end_requires_actual_complete_semantic_raster() {
    let header=b"P6\n1024 768\n255\n";
    let mut ppm=header.to_vec();ppm.resize(header.len()+1024*768*3,0);
    assert!(!xtask::browser::audio_ended_raster(&ppm));
    for color in [[32,96,224],[224,160,32],[32,160,96]] {
        for y in 380..404 {for x in 84..172 {
            let at=header.len()+(y*1024+x)*3;ppm[at..at+3].copy_from_slice(&color);
        }}
        assert_eq!(xtask::browser::audio_ended_raster(&ppm),color==[32,160,96]);
    }
    assert!(!xtask::browser::audio_ended_raster(&ppm[..ppm.len()-1]));
    ppm[header.len()+(380*1024+84)*3]=0;
    assert!(!xtask::browser::audio_ended_raster(&ppm));
    if let Ok(path)=std::env::var("BROWSER_AUDIO_ENDED_RASTER") {
        assert!(xtask::browser::audio_ended_raster(&std::fs::read(path).unwrap()));
    }
}

#[test]
fn audio_qmp_waits_for_fresh_ended_raster_and_times_out_other_states() {
    use std::{fs,process::Command,time::{Duration,SystemTime,UNIX_EPOCH}};
    let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("target/audio-qmp-regression")
        .join(format!("{}-{}",std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    for mode in ["delayed","never","stale","regressed"] {
        let dir=root.join(mode);fs::create_dir_all(&dir).unwrap();
        let serial=dir.join("serial.log");fs::write(&serial,"").unwrap();
        let (completion,lifecycle,display,_)=xtask::qmp::run_browser_audio_qmp(
            Command::new("python3").args(["-c",include_str!("../fixtures/audio_qmp_peer.py"),mode]).arg(&serial),
            Duration::from_millis(1200),&dir.join("qmp.jsonl"),&serial,&dir.join("display.ppm")).unwrap();
        if mode=="delayed" {
            assert!(!completion.timed_out);
            assert!(display.quit_acknowledged);
            assert_eq!(lifecycle.shutdowns,["host-qmp-quit"]);
            assert!(xtask::browser::audio_ended_raster(&fs::read(dir.join("display.ppm")).unwrap()));
        } else {
            assert!(completion.timed_out,"{mode} must hit the bounded deadline");
            assert!(!display.quit_requested,"{mode} must never grant acceptance");
        }
    }
}

#[test]
fn public_audio_discard_requires_async_promise_retirement_and_real_replay() {
    let serial=[
        "AluminOS: browser-native AUDIO-CONSUMER begin worker=20 rate=48000 channels=2",
        "AUDIO-CONTROL discard-request",
        "AluminOS: browser-native AUDIO-CONSUMER discard worker=20 pending=1 frames=5760",
        "AluminOS: browser-native AUDIO-CONSUMER end frames=5760 completed=5760 nonzero=11000",
        "AUDIO-CONTROL discard-resolved",
        "AUDIO-CONTROL released",
        "AluminOS: browser-native AUDIO-CONSUMER close worker=20 frames=5760 completed=5760",
        "AluminOS: browser-native AUDIO-CONSUMER begin worker=24 rate=48000 channels=2",
        "AluminOS: browser-native AUDIO-CONSUMER end frames=24480 completed=24480 nonzero=47920",
    ].join("\n")+"\n";
    xtask::browser::classify_audio_discard_control(&serial).unwrap();
    for bad in [
        serial.replace("discard-resolved","discard-rejected"),
        serial.replace("pending=1","pending=0"),
        serial.replace("AUDIO-CONTROL released\n",""),
        serial.replace("AUDIO-CONTROL discard-resolved\nAUDIO-CONTROL released","AUDIO-CONTROL released\nAUDIO-CONTROL discard-resolved"),
        serial.replace("AUDIO-CONTROL discard-request","AUDIO-CONTROL discard-request\nAUDIO-CONTROL discard-request"),
    ] {assert!(xtask::browser::classify_audio_discard_control(&bad).is_err());}
    if let Ok(path)=std::env::var("BROWSER_AUDIO_CONTROL_SERIAL") {
        xtask::browser::classify_audio_discard_control(&std::fs::read_to_string(path).unwrap()).unwrap();
    }
}

#[test]
fn ext4_page_lifecycle_requires_completion_and_real_shutdown(){
 let s=format!("{}\nAluminOS: EXT4 browser root=mounted profile=/home/browser/profiles\nAluminOS: current-browser title=EXT4 profile read verified\n",browser::READY);
 let d=DisplayEvidence{screenshot_checked:true,quit_requested:true,quit_acknowledged:true};
 let life=Lifecycle{shutdowns:vec!["host-qmp-quit".into()],rejected_event:false};
 assert!(browser::classify_ext4_startup(Some(0),&s,false,&life,&d).is_ok());
 for bad in [s.replace("read verified","pending"),s.replace(browser::READY,""),format!("{s}AluminOS: BROWSER terminal\n"),format!("{s}{s}")]{assert!(browser::classify_ext4_startup(Some(0),&bad,false,&life,&d).is_err());}
 assert!(browser::classify_ext4_startup(Some(0),&s,true,&life,&d).is_err());
 assert!(browser::classify_ext4_startup(Some(0),&s,false,&life,&DisplayEvidence{quit_acknowledged:false,..d}).is_err());
}
