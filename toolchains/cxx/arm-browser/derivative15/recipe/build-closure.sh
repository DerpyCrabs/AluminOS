#!/usr/bin/env bash
# Build only an isolated source-prepared Spark2 closure. Never activates artifacts.
set -euo pipefail
[[ $(hostname -s) == spark-a862 ]] || { echo 'Spark2 only' >&2; exit 2; }
prepared=${1:?Usage: build-closure.sh /isolated/prepared-root [--resume]}
resume=${2:-}
[[ -z "$resume" || "$resume" == --resume ]] || exit 2
[[ "$prepared" == /* && "$prepared" != *[[:space:]]* ]] || exit 2
prepared=$(realpath -e "$prepared")
case "$prepared/" in /home/crab/Projects/AluminOS/|/home/crab/Projects/AluminOS/*|/home/crab/Projects/AluminOS-cxx-entry/*|/home/crab/Projects/AluminOS-cxx-arm/*) echo 'Historical/source workspaces prohibited' >&2; exit 2;; esac
export CXX_WORK="$prepared/work" CXX_JOBS=${CXX_JOBS:-4}
export ALUMINOS_ARM_ISA=${ALUMINOS_ARM_ISA:-armv8-a}
case "$ALUMINOS_ARM_ISA" in
    armv8-a|armv8-a+lse) ;;
    *) echo 'ALUMINOS_ARM_ISA must be armv8-a or armv8-a+lse' >&2; exit 2 ;;
esac
export ALUMINOS_NORMAL_RAM=${ALUMINOS_NORMAL_RAM:-0}
# Preserve the accepted libc's section-GC link contract for every rebuilt TU.
export ALUMINOS_LIBC_SECTIONS=1
[[ "$ALUMINOS_NORMAL_RAM" =~ ^[01]$ ]] || { echo 'ALUMINOS_NORMAL_RAM must be 0 or 1' >&2; exit 2; }
[[ "$CXX_JOBS" =~ ^[1-4]$ ]] || { echo 'CXX_JOBS must be 1..4; reserve aggregate capacity before running' >&2; exit 2; }
scripts="$prepared/recipe-snapshot/toolchains/cxx"
[[ -f "$prepared/preparation-manifest.json" && -f "$scripts/browser.sh" ]] || exit 2
state="$prepared/closure-build"
if [[ -e "$state" && "$resume" != --resume ]]; then echo 'Existing build state: diagnose before explicit --resume' >&2; exit 2; fi
mkdir -p "$state"
# Never reuse successful stages under changed source recipes or build policy.
python3 - "$prepared" "$state" "$resume" <<'PY_POLICY'
import hashlib,json,os,sys
from pathlib import Path
p,state=map(Path,sys.argv[1:3]); resume=sys.argv[3]
snapshot=p/'recipe-snapshot'
policy=dict(arm_isa=os.environ['ALUMINOS_ARM_ISA'],normal_ram=os.environ['ALUMINOS_NORMAL_RAM'],libc_sections=os.environ['ALUMINOS_LIBC_SECTIONS'],jobs=os.environ['CXX_JOBS'],
 recipes={str(f.relative_to(snapshot)):hashlib.file_digest(f.open('rb'),'sha256').hexdigest() for f in sorted(snapshot.rglob('*')) if f.is_file()},
 preparation_manifest_sha256=hashlib.file_digest((p/'preparation-manifest.json').open('rb'),'sha256').hexdigest())
lock=state/'build-policy.json'
if lock.exists():
 assert json.loads(lock.read_text())==policy, 'Build policy/recipes changed: use a new prepared root'
else:
 assert not resume, 'Resume requires an existing policy record'
 with lock.open('x') as f: f.write(json.dumps(policy,indent=2)+'\n')
PY_POLICY
# Attempts are immutable. Only successful stages may be skipped on explicit resume.
run() {
    local stage=$1; shift
    [[ ! -f "$state/$stage.ok" ]] || return 0
    local attempt
    attempt=$(mktemp -d "$state/$stage.attempt.XXXXXX")
    printf '%q ' "$@" > "$attempt/command"; printf '\n' >> "$attempt/command"
    set +e
    "$@" > >(tee "$attempt/output.log") 2>&1
    local rc=$?
    set -e
    printf '%s\n' "$rc" > "$attempt/status"
    [[ "$rc" == 0 ]] || { echo "Failed $stage; diagnose $attempt before --resume" >&2; exit "$rc"; }
    printf '%s\n' "$attempt" > "$state/$stage.ok"
}
# Source integrity is checked once, before intentional overlay installation.
run source-integrity python3 - "$prepared" <<'PY'
import hashlib,json,sys
from pathlib import Path
p=Path(sys.argv[1]); m=json.loads((p/'preparation-manifest.json').read_text())
assert m['stage']=='sources-only'
assert (p/'work').resolve()==p/'work', 'work must not redirect to a historical tree'
assert all(f.resolve().is_relative_to(p/'work') for f in (p/'work').rglob('*') if f.is_symlink()), 'prepared work symlink escapes isolation'
for name,digest in m['files'].items():
 f=p/name
 assert f.is_file() and hashlib.file_digest(f.open('rb'),'sha256').hexdigest()==digest,name
assert not any((p/'work/build').glob('*')), 'prepared build directory must be empty'
PY
run overlays python3 - "$CXX_WORK" <<'PY'
import shutil,sys
from pathlib import Path
w=Path(sys.argv[1]); m=w/'native-source/mlibc'; a=w/'accepted-allocator-overlay'
# Install actual canonical source headers so all transitive consumers, including
# build-system probes, see the accepted allocator without ambient CPPFLAGS.
s=w/'accepted-libc-sysdeps'
for name in ('sysdeps.cpp','glue.cpp','meson.build'):
 shutil.copyfile(s/name,m/'sysdeps/aluminos'/name)
shutil.copytree(s/'include',m/'sysdeps/aluminos/include',dirs_exist_ok=True)
shutil.copytree(w/'accepted-libc-include',m/'sysdeps/aluminos/include',dirs_exist_ok=True)
shutil.copyfile(a/'allocator.cpp',m/'options/internal/generic/allocator.cpp')
shutil.copyfile(a/'include/mlibc/allocator.hpp',m/'options/internal/include/mlibc/allocator.hpp')
shutil.copyfile(a/'include/frg/sharded_slab.hpp',m/'subprojects/frigg/include/frg/sharded_slab.hpp')
shutil.copytree(a/'include/aluminos',m/'sysdeps/aluminos/include/aluminos',dirs_exist_ok=True)
shutil.copyfile(a/'include/retention-log.h',m/'sysdeps/aluminos/include/retention-log.h')
PY
run bootstrap bash "$scripts/entry.sh" bootstrap
run headers bash "$scripts/native.sh" headers aarch64
# native.sh headers copies the original personality include tree last. Restore
# accepted ABI headers immediately, before any target compile/configuration.
run accepted-headers python3 - "$CXX_WORK" <<'PY'
import shutil,sys
from pathlib import Path
w=Path(sys.argv[1]); dest=w/'sysroots/aarch64/usr/include'
for name in ('aluminos', 'pkgconfig'):
 (dest.parent/'lib'/name).mkdir(parents=True,exist_ok=True)
shutil.copytree(w/'accepted-libc-include',dest,dirs_exist_ok=True)
shutil.copytree(w/'accepted-allocator-overlay/include/aluminos',dest/'aluminos',dirs_exist_ok=True)
shutil.copyfile(w/'accepted-allocator-overlay/include/retention-log.h',dest/'retention-log.h')
PY
run libc bash "$scripts/runtime.sh" libc aarch64
run builtins bash "$scripts/runtime.sh" builtins aarch64
run runtimes env CXX_LOCALIZATION=ON bash "$scripts/native.sh" runtimes aarch64
run native-deps bash "$scripts/native.sh" deps aarch64
for stage in icu-host host-deps host-tools gperf-host gn-host; do
    run "$stage" bash "$scripts/browser.sh" "$stage" host
done
for stage in icu simple-deps openssl web-deps font-deps image-deps sdl skia-fonts ffmpeg native-browser; do
    run "$stage" bash "$scripts/browser.sh" "$stage" aarch64
done
# Entry and allocator bridge must inherit the actual configured compile command,
# not a guessed list of include/config flags or commands from historical trees.
run entry-bridge python3 - "$CXX_WORK" "$scripts" <<'PY'
import json,os,shlex,subprocess,sys
from pathlib import Path
w=Path(sys.argv[1]); scripts=Path(sys.argv[2]); out=w/'closure-extra';out.mkdir(exist_ok=True)
os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
def compile_from(db,suffix,src,obj,includes):
 rows=json.loads(db.read_text()); rows=[r for r in rows if r['file'].endswith(suffix)]
 assert len(rows)==1,(suffix,len(rows))
 r=rows[0]; args=r.get('arguments') or shlex.split(r['command']); flags=[];i=1
 while i<len(args):
  if args[i] in ('-c','-o','-MQ','-MF','-MT'):i+=2
  elif args[i] in ('-MD','-MMD'):i+=1
  else:flags.append(args[i]);i+=1
 command=[args[0],*[f'-I{p}' for p in includes],*flags,'-ffunction-sections','-fdata-sections','-MD','-MF',str(obj)+'.d','-c',str(src),'-o',str(obj)]
 (out/(obj.name+'.command.json')).write_text(json.dumps(dict(argv=command,cwd=r['directory']),indent=2)+'\n')
 subprocess.run(command,cwd=r['directory'],check=True)
compile_from(w/'build/aarch64-browser/compile_commands.json','/AluminOSBrowser/Engine.cpp',w/'entry/entry.cpp',out/'entry.o',[w/'entry'])
compile_from(w/'build/aarch64-libc/compile_commands.json','/options/internal/generic/allocator.cpp',w/'accepted-allocator-overlay/allocator-bridge.cpp',out/'allocator-bridge.o',[w/'accepted-allocator-overlay/include',w/'accepted-libc-include',w/'accepted-libc-sysdeps/include'])
subprocess.run([str(w/'host/usr/lib/llvm-19/bin/llvm-ar'),'rcsD',str(out/'libaluminos-browser-entry.a'),str(out/'entry.o')],check=True)
PY
run gather python3 - "$CXX_WORK" "$scripts" "$state" <<'PY'
import hashlib,json,shutil,sys,tempfile
from pathlib import Path
w,s,state=map(Path,sys.argv[1:]); inv=json.loads((s/'arm-browser/derivative15/inventory.json').read_text()); dest=Path(tempfile.mkdtemp(prefix='archives.',dir=state))
rows=[]
for item in inv['accepted_archives']:
 name=item['name']
 if name=='libaluminos-browser-entry.a': p=w/'closure-extra'/name
 elif name.startswith('liblagom-'):p=w/'build/aarch64-browser/lib'/name
 elif name in ('libskia-raster-fonts.a','libskshaper.a','libskunicode_core.a','libskunicode_icu.a'):p=w/'sysroots/aarch64/usr/lib/aluminos'/name
 elif name=='libclang_rt.builtins-aarch64.a':
  candidates=list((w/'sysroots/aarch64/usr').rglob(name));assert len(candidates)==1,candidates;p=candidates[0]
 else:p=w/'sysroots/aarch64/usr/lib'/name
 assert p.is_file(),str(p)
 shutil.copyfile(p,dest/name)
 rows.append(dict(name=name,source=str(p),sha256=hashlib.file_digest(p.open('rb'),'sha256').hexdigest()))
assert len(rows)==76
shutil.copyfile(w/'closure-extra/allocator-bridge.o',dest/'allocator-bridge.o')
(state/'archive-manifest.json').write_text(json.dumps(dict(directory=str(dest),archives=rows,allocator_bridge_sha256=hashlib.file_digest((dest/'allocator-bridge.o').open('rb'),'sha256').hexdigest(),accepted=False,activation=False),indent=2)+'\n')
PY
printf '%s\n' 'Build/gather complete; provenance, member coverage, closure link and runtime acceptance remain required. No activation performed.'
