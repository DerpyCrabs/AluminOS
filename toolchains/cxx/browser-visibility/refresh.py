#!/usr/bin/env python3
"""Spark2 isolated visibility and refresh correction; preserve prior archives."""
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
new = new.replace(needle, needle + '\n    m_paint_refresh_timer = Core::Timer::create_repeating(16, [] {\n        Web::HTML::main_thread_event_loop().queue_task_to_update_the_rendering();\n    });\n    m_paint_refresh_timer->start();')
new = new.replace('    m_open = false;', '    m_open = false;\n    if (m_paint_refresh_timer) m_paint_refresh_timer->stop();\n    m_paint_refresh_timer = nullptr;')
overlay = out/'source/Libraries/AluminOSBrowser'; overlay.mkdir(parents=True)
header = old.with_suffix('.h').read_text()
assert header.count('    GC::Ptr<Web::Page> m_page;') == 1
header = header.replace('#pragma once', '#pragma once\n#include <LibCore/Timer.h>').replace('    GC::Ptr<Web::Page> m_page;', '    GC::Ptr<Web::Page> m_page;\n    RefPtr<Core::Timer> m_paint_refresh_timer;')
(overlay/'NativeView.h').write_text(header)
source = overlay/'NativeView.cpp'; source.write_text(new)
commands = json.loads((w/'build/x86_64-browser/compile_commands.json').read_text())
base = next(c for c in commands if c['file'].endswith('/AluminOSBrowser/NativeView.cpp'))
args=shlex.split(base['command']); flags=[]; i=1
while i<len(args):
    if args[i] in ('-c','-o'): i+=2
    else: flags.append(args[i]); i+=1
obj=out/'NativeView.cpp.o'
run('compile',[args[0],'-I'+str(out/'source/Libraries'),*flags,'-ffunction-sections','-fdata-sections','-fno-color-diagnostics','-c',source,'-o',obj])
engine_base = next(c for c in commands if c['file'].endswith('/AluminOSBrowser/Engine.cpp'))
engine_args=shlex.split(engine_base['command']); engine_flags=[]; i=1
while i<len(engine_args):
    if engine_args[i] in ('-c','-o'): i+=2
    else: engine_flags.append(engine_args[i]); i+=1
engine_obj=out/'Engine.cpp.o'
run('compile-engine',[engine_args[0],'-I'+str(out/'source/Libraries'),*engine_flags,'-ffunction-sections','-fdata-sections','-fno-color-diagnostics','-c',engine_base['file'],'-o',engine_obj])
original=Path('/tmp/aluminos-browser-inputs/frozen/liblagom-webview.a')
archive=out/original.name; shutil.copyfile(original,archive); archive.chmod(0o644)
run('archive',[llvm/'llvm-ar','rDs',archive,obj,engine_obj])
members=run('members-before',[llvm/'llvm-ar','t',original]).splitlines()
assert members==run('members-after',[llvm/'llvm-ar','t',archive]).splitlines()
changed=[]
for member in members:
    if subprocess.check_output([str(llvm/'llvm-ar'),'p',str(original),member]) != subprocess.check_output([str(llvm/'llvm-ar'),'p',str(archive),member]): changed.append(member)
assert sorted(changed)==['Engine.cpp.o','NativeView.cpp.o'], changed
(out/'provenance.json').write_text(json.dumps({'original_source':str(old),'original_source_sha256':sha(old),'source_sha256':sha(source),'header_sha256':sha(overlay/'NativeView.h'),'original_archive_sha256':sha(original),'archive_sha256':sha(archive),'changed_members':changed},indent=2)+'\n')
print(out)
