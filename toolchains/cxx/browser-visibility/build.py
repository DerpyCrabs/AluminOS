#!/usr/bin/env python3
"""Spark2 isolated one-object visibility correction; preserve prior archives."""
import hashlib, json, os, shlex, shutil, socket, subprocess, sys
from pathlib import Path
assert socket.gethostname().split('.')[0] == 'spark-a862'
w = Path.home() / 'Projects/AluminOS-cxx-entry'
out = Path(sys.argv[1]); out.mkdir()
llvm = w / 'host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH'] = str(w / 'host/usr/lib/aarch64-linux-gnu')
def sha(p):
    return hashlib.file_digest(p.open('rb'), 'sha256').hexdigest()
def run(name, args):
    args = list(map(str, args))
    (out / (name + '.command.json')).write_text(json.dumps(args, indent=2)+'\n')
    result = subprocess.run(args, cwd=w/'build/x86_64-browser', capture_output=True, text=True)
    (out / (name + '.log')).write_text(result.stdout+result.stderr)
    (out / (name + '.status')).write_text(str(result.returncode)+'\n')
    if result.returncode: raise SystemExit(result.stderr)
    return result.stdout
old = w/'native-source/ladybird/Libraries/AluminOSBrowser/NativeView.cpp'
text = old.read_text()
needle = '    resize(m_screen.size());'
assert text.count(needle) == 1
assert 'set_system_visibility_state' not in text
new = text.replace(needle, '    m_page->top_level_traversable()->set_system_visibility_state(Web::HTML::VisibilityState::Visible);\n'+needle)
source = out/'NativeView.cpp'; source.write_text(new)
commands = json.loads((w/'build/x86_64-browser/compile_commands.json').read_text())
base = next(c for c in commands if c['file'].endswith('/AluminOSBrowser/NativeView.cpp'))
args=shlex.split(base['command']); flags=[]; i=1
while i<len(args):
    if args[i] in ('-c','-o'): i+=2
    else: flags.append(args[i]); i+=1
obj=out/'NativeView.cpp.o'
run('compile',[args[0],*flags,'-ffunction-sections','-fdata-sections','-fno-color-diagnostics','-c',source,'-o',obj])
original=Path('/tmp/aluminos-browser-inputs/frozen/liblagom-webview.a')
archive=out/original.name; shutil.copyfile(original,archive); archive.chmod(0o644)
run('archive',[llvm/'llvm-ar','rDs',archive,obj])
members=run('members-before',[llvm/'llvm-ar','t',original]).splitlines()
assert members==run('members-after',[llvm/'llvm-ar','t',archive]).splitlines()
changed=[]
for member in members:
    if subprocess.check_output([str(llvm/'llvm-ar'),'p',str(original),member]) != subprocess.check_output([str(llvm/'llvm-ar'),'p',str(archive),member]): changed.append(member)
assert changed==['NativeView.cpp.o'], changed
(out/'provenance.json').write_text(json.dumps({'original_source':str(old),'original_source_sha256':sha(old),'source_sha256':sha(source),'original_archive_sha256':sha(original),'archive_sha256':sha(archive),'changed_members':changed},indent=2)+'\n')
print(out)
