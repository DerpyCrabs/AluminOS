"""Prebuilt validator dispatch/legacy boundary controls; no image or guest."""
import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
ROOT=Path(__file__).resolve().parents[2]
def load(name,path):
 spec=importlib.util.spec_from_file_location(name,path);m=importlib.util.module_from_spec(spec);spec.loader.exec_module(m);return m
observer=load('clock_cli_observer',Path(__file__).with_name('clock_observer.py'));mode=load('clock_cli_mode',Path(__file__).with_name('kvm_modes.py'))
def main():
 mode.x86.require_mind_lane();tool,proof=observer.verify_tool();base=ROOT/'target/clock-cli-controls';base.mkdir(parents=True,exist_ok=True);out=Path(tempfile.mkdtemp(prefix='validator-',dir=base))
 original=dict(phase='final',policy='legacy-browser-450',start_ns=1_000_000_000_000,finish_ns=1_450_000_000_000,elapsed_ns=450_000_000_000,dates=[[900,2000],[900,2000]])
 cases=[('legacy450',original,0),('legacy-after450',{**original,'finish_ns':1_450_000_000_001,'elapsed_ns':450_000_000_001},1),('initial-admission',{**original,'phase':'initial-admission','finish_ns':1_000_000_000_000,'elapsed_ns':0},0),('unknown-policy',{**original,'policy':'ambient-flag'},1)]
 for name,payload,expected in cases:
  path=out/(name+'.json');path.write_text(json.dumps(payload,indent=2)+'\n')
  with(out/(name+'.log')).open('wb')as log:result=subprocess.run([str(tool),'verify-clock-evidence',str(path)],stdout=log,stderr=subprocess.STDOUT,env={'PATH':'/usr/bin:/bin','LC_ALL':'C'})
  assert (result.returncode!=0)==bool(expected),name
  if name=='initial-admission':assert json.loads((out/(name+'.log')).read_text())['qualified']is False
 (out/'tool-proof.json').write_text(json.dumps(proof,indent=2)+'\n');print(out)
if __name__=='__main__':main()
