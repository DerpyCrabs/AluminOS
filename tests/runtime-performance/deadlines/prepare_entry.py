#!/usr/bin/env python3
"""Compile only a diagnostic entry archive on Spark2, retaining every input."""
import argparse, hashlib, json, os, shlex, socket, subprocess
from pathlib import Path
p=argparse.ArgumentParser(description=__doc__);p.add_argument('output',type=Path);a=p.parse_args()
assert socket.gethostname().split('.')[0]=='spark-a862'
root=Path(__file__).resolve().parents[3]
w=Path('/home/crab/Projects/AluminOS-cxx-entry')
out=a.output.resolve();out.mkdir()
original=(root/'toolchains/cxx/arm-browser/derivative10/source/entry.cpp').read_text()
assert hashlib.sha256(original.encode()).hexdigest()=='c23e8ef0372f7e959297027845030090d47416f58e23359c58f14454f18aa633'
source=original.replace('#include "entry.h"', '''#include "entry.h"
#include <LibJS/Runtime/Realm.h>
#include <LibJS/Runtime/VM.h>
extern "C" void aluminos_deadline_phase_v1(uint32_t);''')
needle='''    if (kind == 1) {
        // Native DOM observations'''
replacement='''    if (kind == 1) {
        // Diagnostic-only synchronous phase channel. No workload/clock change.
        auto& realm = document->relevant_settings_object().realm();
        auto& global = realm.global_object();
        auto name = "__aluminos_deadline_phase"_utf16_fly_string;
        if (!global.storage_get(name).has_value()) {
            global.define_native_function(realm, name, [](JS::VM& vm) -> JS::ThrowCompletionOr<JS::Value> {
                aluminos_browser_v1_assert_owner_thread();
                aluminos_deadline_phase_v1(vm.argument(0).to_boolean() ? 1 : 0);
                return JS::js_undefined();
            }, 1, 0);
            aluminos_deadline_phase_v1(2);
        }
        // Native DOM observations'''
assert source.count(needle)==1;source=source.replace(needle,replacement)
(out/'entry.cpp').write_text(source)
(out/'entry.h').write_bytes((root/'toolchains/cxx/arm-browser/derivative10/source/entry.h').read_bytes())
# Match the candidate's unchanged public NativeView/Engine interface instead of
# inheriting an older installed frontend header from the compiler checkout.
import shutil
shutil.copytree(root/'personality/libc/browser',out/'include/AluminOSBrowser')
commands=json.loads((w/'build/aarch64-browser/compile_commands.json').read_text())
base=next(c for c in commands if c['file'].endswith('/AluminOSBrowser/Engine.cpp'))
argv=shlex.split(base['command']);argv[argv.index('-o')+1]=str(out/'entry.o');argv[argv.index('-c')+1]=str(out/'entry.cpp')
argv=[('-mno-strict-align' if x=='-mstrict-align' else x) for x in argv]
argv[1:1]=['-I'+str(out/'include'),'-I'+str(out/'include/AluminOSBrowser/include'),'-I'+str(out)]
env=os.environ.copy();env['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
for key in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'):env.pop(key,None)
(out/'compile-command.json').write_text(json.dumps(argv,indent=2)+'\n')
with (out/'compile.log').open('w') as log:
 result=subprocess.run(argv,cwd=base['directory'],env=env,stdout=log,stderr=subprocess.STDOUT)
(out/'compile.status').write_text(str(result.returncode)+'\n')
if result.returncode:raise SystemExit((out/'compile.log').read_text())
subprocess.run([str(w/'host/usr/lib/llvm-19/bin/llvm-ar'),'rcs',str(out/'libaluminos-browser-entry.a'),str(out/'entry.o')],env=env,check=True)
(out/'inputs.json').write_text(json.dumps(dict(diagnostic_only=True,official_score=False,original_entry_sha256=hashlib.sha256(original.encode()).hexdigest(),source_sha256=hashlib.sha256(source.encode()).hexdigest(),archive_sha256=hashlib.sha256((out/'libaluminos-browser-entry.a').read_bytes()).hexdigest(),compiler_sha256=hashlib.sha256(Path(argv[0]).read_bytes()).hexdigest()),indent=2)+'\n')
print(out)
