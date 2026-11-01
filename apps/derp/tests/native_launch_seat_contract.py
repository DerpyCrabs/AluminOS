#!/usr/bin/env python3
"""Actual production Seat routes release edges to current focus: ARM host only."""
import argparse,hashlib,json,os,shutil,subprocess
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def main():
 p=argparse.ArgumentParser(description=__doc__);p.add_argument('output',type=Path);a=p.parse_args();out=a.output.absolute()
 if os.uname().machine!='aarch64'or out.resolve()!=out or out.exists()or not out.is_relative_to(ROOT/'artifacts'):raise ValueError('assigned ARM/fresh owned output required')
 inv=ROOT/'target/xtask/logs/run-1793501465638593148-2217203';manifest=inv/'source-manifest.json';assert sha(manifest)=='d56bd87136d00d56657c5ea45306a9f92b20d72fedabc492ba5a514deb5531f7';pins=json.loads(manifest.read_text())['files'];out.mkdir(parents=True);base=ROOT/'target/native-files-launch01';positive=base/'seat-source-positive';negative=base/'seat-source-old-target-mutant';assert not positive.exists()and not negative.exists();positive.mkdir(parents=True)
 for name in('drivers/input','ui/scene','ui/desktop'):shutil.copytree(inv/'source'/name,positive/name,ignore=shutil.ignore_patterns('target','artifacts','__pycache__','Cargo.lock'))
 shutil.copytree(ROOT/'tests/browser-input',positive/'tests/browser-input',ignore=shutil.ignore_patterns('target','artifacts','__pycache__','Cargo.lock'))
 for name in('kernel/src/browser_input.rs','kernel/src/browser_services.rs','rust-toolchain.toml'):
  path=positive/name;path.parent.mkdir(parents=True,exist_ok=True);shutil.copy2(inv/'source'/name,path);assert sha(path)==pins[name]
 assert sha(positive/'kernel/src/browser_input.rs')=='144c50bda98976e398df64d5bcd8ebcf90d3472560f79bc5481fed069ddb87a2';env=dict(os.environ)
 for key in('RUSTFLAGS','CARGO_ENCODED_RUSTFLAGS','CARGO_BUILD_TARGET','RUSTC_WRAPPER','RUSTC_WORKSPACE_WRAPPER'):env.pop(key,None)
 env['CARGO_BUILD_JOBS']='8';cargo=str(Path.home()/'.cargo/bin/cargo');version=subprocess.check_output([cargo,'+nightly-2026-10-26','-vV'],env=env,text=True);cases=[]
 def execute(name,argv):
  with(out/(name+'.log')).open('wb')as log:return subprocess.run(argv,cwd=positive,env=env,stdout=log,stderr=subprocess.STDOUT).returncode
 lock=[cargo,'+nightly-2026-10-26','generate-lockfile','--offline','--manifest-path',str(positive/'tests/browser-input/Cargo.toml')];assert execute('private-offline-lock',lock)==0
 shutil.copytree(positive,negative);test=negative/'tests/browser-input/src/lib.rs';text=test.read_text();needle='assert_eq!(*window,Some(new),"release owner")';assert text.count(needle)==1;test.write_text(text.replace(needle,'assert_eq!(*window,Some(old),"release owner")'))
 for name,source,expected in[('actual-production-seat',positive,0),('old-release-target-expectation',negative,101)]:
  argv=[cargo,'+nightly-2026-10-26','test','--offline','--locked','--target-dir',str(base/(name+'-cargo')),'--manifest-path',str(source/'tests/browser-input/Cargo.toml'),'launch_chord_releases_follow_current_view_after_new_focus','--','--nocapture'];exit=execute(name,argv);assert exit==expected,'production Seat outcome differs';cases.append({'case':name,'exit':exit,'argv':argv,'test_source_sha256':sha(source/'tests/browser-input/src/lib.rs'),'Cargo_lock_sha256':sha(source/'tests/browser-input/Cargo.lock'),'production_Seat_sha256':sha(source/'kernel/src/browser_input.rs')})
 result={'scope':'actual frozen production Seat/currentfocus T/N release routing ARM Cargo fixture; no OS/image/VM','guest_source_manifest_sha256':sha(manifest),'source_files':{name:sha(positive/name)for name in('kernel/src/browser_input.rs','kernel/src/browser_services.rs','tests/browser-input/src/lib.rs','tests/browser-input/build.rs')},'cargo_version':version,'cases':cases,'runner_sha256':sha(Path(__file__))};(out/'result.json').write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result,indent=2))
if __name__=='__main__':main()
