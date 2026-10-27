#!/usr/bin/env python3
import json,os,socket,subprocess,sys
from pathlib import Path
if socket.gethostname().split('.')[0]!='spark-a862':raise SystemExit('Spark 2 only')
w=Path(os.environ.get('CXX_WORK',str(Path.home()/'Projects/AluminOS-cxx-entry')))
a=sys.argv[1]
assert a in ('aarch64','x86_64')
l=w/'host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
for lib in ('web','webview'):
 p=w/f'build/{a}-browser/lib/liblagom-{lib}.a'
 assert p.exists(), 'Missing genuine native '+str(p)
 members=subprocess.check_output([str(l/'llvm-ar'),'t',str(p)],text=True).splitlines()
 assert len(members)>2000 if lib=='web' else len(members)>=8
 symbols=subprocess.check_output([str(l/'llvm-nm'),'-C',str(p)],text=True)
 assert 'IPC::' not in symbols, 'Serialized transport/value code retained in '+lib
 if lib=='webview':
  assert 'AluminOSBrowser::initialize_engine(' in symbols
  assert 'AluminOSBrowser::NativeView::page_did_paint(' in symbols
  assert 'AluminOSBrowser::CoreLoopManager::register_timer(' in symbols
 out=w/f'logs/native-browser/{a}-audit'
 assert not (out/f'{lib}-remaining.txt').read_text().strip()
 assert len((out/f'{lib}-personality.txt').read_text().splitlines())==108
 assert len((out/f'{lib}-browser-native.txt').read_text().splitlines())==(4 if lib=='web' else 10)
 command=json.loads((out/f'{lib}-command.json').read_text())
 assert '--no-undefined' in command and '--whole-archive' in command and '--gc-sections' not in command
 assert (out/f'{lib}-link.status').read_text().strip()=='1'
 print(a,lib,len(members),'objects; no IPC symbols; strict link retains only documented imports')
print('Compile/link-inventory milestone only; no target execution or input-runtime claim.')
