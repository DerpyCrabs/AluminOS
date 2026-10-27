#!/usr/bin/env python3
"""Prepare only a disposable Spark diagnostic; no production acceptance changes.
Clone a prior reused-ELF browser harness first, then pass its directory, the
reviewed linked input source directory, and the explicit ELF hash.
"""
import hashlib,json,shutil,socket,sys
from pathlib import Path
assert socket.gethostname().split('.')[0]=='spark-a862'
r=Path(sys.argv[1]);source=Path(sys.argv[2]);expected=sys.argv[3]
elf=source/'interaction-rejection-kernel.elf'
assert hashlib.file_digest(elf.open('rb'),'sha256').hexdigest()==expected
proof=r/'diagnostic-linked-input';dest=proof/'kernel.elf';dest.chmod(0o644);shutil.copyfile(elf,dest);dest.chmod(0o444)
for name in ['kernel/src/browser_input.rs','kernel/src/browser_owner.rs','kernel/src/browser_services.rs','kernel/src/browser_guest.rs','kernel/src/main.rs','kernel/build.rs','kernel/Cargo.toml','Cargo.toml','Cargo.lock','personality/browser-interaction/src/lib.rs']:
 p=proof/'input-source'/name;p.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(source/name,p);p.chmod(0o444)
for name in ['rejection-link.log','rejection-layout.log']:
 shutil.copyfile(source/name,proof/name)
combined=Path('/tmp/aluminos-browser-interaction-render-01')
shutil.copyfile(combined/'provenance.json',proof/'input-combined-provenance.json')
shutil.copyfile(combined/'inputs/inputs-manifest.json',proof/'input-combined-inputs-manifest.json')
shutil.copytree(combined/'source',proof/'input-cxx-source')
(proof/'input-source.sha256').write_text(''.join(hashlib.sha256(p.read_bytes()).hexdigest()+'  '+str(p.relative_to(proof))+'\n' for p in sorted((proof/'input-source').rglob('*')) if p.is_file()))
p=r/'xtask/src/main.rs';p.chmod(0o644);s=p.read_text()
# Replace only the explicit old-ELF verification statement.
line=next(line for line in s.splitlines() if 'verify(&kernel, "' in line)
s=s.replace(line,'    verify(&kernel, "'+expected+'")?;');p.write_text(s)
# Exact page test and a real cancellable beforeinput path, all served over HTTPS.
p=r/'xtask/https_fixture.py';p.chmod(0o644);s=p.read_text();s=s.replace('source.value.length > 0 && source.value === destination.value',"source.value === 'café' && destination.value === 'café'")
s=s.replace("source.addEventListener('input', changed);", "source.addEventListener('beforeinput', event => { if (event.data === 'x' && source.value === '') event.preventDefault(); });\nsource.addEventListener('input', changed);")
p.write_text(s)
# Reuse text's genuine QMP event encoding with a finite browser scenario.
p=r/'xtask/src/text.rs';p.chmod(0o644);s=p.read_text();s+='''
pub fn browser_diagnostic_command(index:u8)->Option<Value> {
    let events=match index {
        0|31=>{let (x,y)=if index==0{(100u32,330u32)}else{(550,330)};
            json!([{"type":"abs","data":{"axis":"x","value":(x*32767+511)/1023}},
                {"type":"abs","data":{"axis":"y","value":(y*32767+383)/767}}])},
        1|2|32|33=>json!([{"type":"btn","data":{"down":index==1||index==32,"button":"left"}}]),
        _=>{let(key,down)=match index {
            3|7|25|34=>("ctrl",true),6|10|30|37=>("ctrl",false),
            4|35=>("v",true),5|36=>("v",false),8=>("z",true),9=>("z",false),
            11=>("x",true),12=>("x",false),13|28=>("c",true),14|29=>("c",false),
            15|26=>("a",true),16|27=>("a",false),17=>("f",true),18=>("f",false),
            19=>("alt",true),20=>("apostrophe",true),21=>("apostrophe",false),22=>("alt",false),
            23=>("e",true),24=>("e",false),_=>return None};
            json!([{"type":"key","data":{"down":down,"key":{"type":"qcode","data":key}}}])}
    };
    Some(json!({"execute":"input-send-event","arguments":{"events":events},"id":format!("text-diagnostic-action-{index}")}))
}
''';p.write_text(s)
checker=Path(__file__).with_name('diagnostic-check.py').read_text()
p=r/'xtask/src/qmp.rs';p.chmod(0o644);s=p.read_text();s=s.replace('    let mut register_samples = 0u64;','    let mut register_samples = 16u64;')
s=s.replace('    let mut shots = 0u64;', '    let mut shots = 0u64;\n    let mut diagnostic_stage=0u8;\n    let mut diagnostic_action=0u8;\n    let mut diagnostic_next=Instant::now();')
needle='                    if let Some(preedit) = preedit {';assert s.count(needle)==1
s=s.replace(needle,'''                    if true { // Diagnostic only: Browser acceptance stays unavailable.
                        let serial=fs::read_to_string(serial_path)?;
                        if serial.contains("TEST FAIL") {return Err(io::Error::other("browser diagnostic guest failed"));}
                        if let Some(id)=protocol.input_ack.take() {
                            if id.starts_with("text-diagnostic-shot-") {
                                let phase=if diagnostic_stage==0{"baseline"}else if diagnostic_stage==2{"preedit"}else{"final"};
                                let path=log_path.with_file_name(format!("browser-{phase}.ppm"));
                                if diagnostic_browser_check(&path,phase,log_path,timeout.saturating_sub(started.elapsed()))? {
                                    diagnostic_stage+=1;
                                    writeln!(log,"diagnostic barrier {phase} passed")?;
                                }
                            }
                            diagnostic_next=Instant::now()+Duration::from_millis(250);
                        }
                        if diagnostic_action==23 && diagnostic_stage==1 {diagnostic_stage=2;}
                        if diagnostic_action==38 && diagnostic_stage==3 {diagnostic_stage=4;}
                        if Instant::now()>=diagnostic_next && serial.contains("browser-response id=1 finish=0") {
                            let command=if matches!(diagnostic_stage,0|2|4) {
                                let phase=if diagnostic_stage==0{"baseline"}else if diagnostic_stage==2{"preedit"}else{"final"};
                                let path=log_path.with_file_name(format!("browser-{phase}.ppm"));
                                match fs::remove_file(&path){Ok(())=>(),Err(e) if e.kind()==io::ErrorKind::NotFound=>(),Err(e)=>return Err(e)}
                                Some(json!({"execute":"screendump","arguments":{"filename":path},"id":format!("text-diagnostic-shot-{phase}")}))
                            }else if diagnostic_stage==1||diagnostic_stage==3 {
                                let command=text::browser_diagnostic_command(diagnostic_action);diagnostic_action+=1;command
                            }else{
                                protocol.evidence.quit_requested=true;
                                Some(json!({"execute":"quit","id":"display-quit"}))
                            };
                            if let Some(command)=command {
                                protocol.pending=command["id"].as_str().map(str::to_owned);
                                Protocol::send(connection,&mut log,&command)?;
                            }
                        }
                    } else if let Some(preedit) = preedit {''')
s+='\nfn diagnostic_browser_check(path:&Path,phase:&str,log_path:&Path,timeout:Duration)->io::Result<bool> {\n'
s+='    let mut source=String::from("ns={\\\"__name__\\\":\\\"parser\\\"}\\nexec(");\n'
s+='    source.push_str(&serde_json::to_string(include_str!("../../scripts/test-display.py"))?);\n'
s+='    source.push_str(",ns)\\nparse=ns[\\\"parse\\\"];pixel=ns[\\\"pixel\\\"]\\n");\n'
s+='    source.push_str('+json.dumps(checker)+');\n'
s+='    let log=fs::File::create(log_path.with_file_name(format!("browser-{phase}-check.txt")))?;\n'
s+='    let result=crate::run_bounded(Command::new("python3").args(["-c",&source]).arg(path).arg(phase).stdout(log.try_clone()?).stderr(log),timeout)?;\n    Ok(!result.timed_out && result.status.success())\n}\n'
p.write_text(s)
(r/'INPUT-DIAGNOSTIC.txt').write_text('38 ordered QMP commands: unset paste, empty undo, cancelled x, then caf/dead acute/e and selection/copy/paste. Actual PPM barriers; final command remains failed by browser_acceptance. No production classifier is changed.\n')
