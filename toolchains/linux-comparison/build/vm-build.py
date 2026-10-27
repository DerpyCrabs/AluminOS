#!/usr/bin/env python3
"""Genuine Linux Qt build inside the parent-provisioned ARM Ubuntu VM only."""
import hashlib,json,os,platform,shutil,subprocess,sys,tarfile,time
from pathlib import Path
root=Path(sys.argv[1]).resolve();logs=root/'logs';logs.mkdir(exist_ok=True)
assert os.environ.get('ALUMINOS_LINUX_VM_BUILD')=='1','parent-verified VM authorization marker required'
assert platform.machine()=='aarch64'
assert 'ID=ubuntu' in Path('/etc/os-release').read_text()
source_sha='8016ade99c0cc7890da3ca3243a99ce7040930a6664e5228c0522f5363b4ab24'
commit='197c851802f23cf956800d8dfe5083e18a424490';baseline='2fa7118fb2ce0c27ab73e08ab1991f4cb67af880'
tools=root/'tools/host';llvm=tools/'usr/lib/llvm-19/bin';cmake=tools/'python/cmake/data/bin/cmake';ninja=tools/'python/ninja/data/bin/ninja'
os.environ.update(PATH=':'.join(map(str,(llvm,cmake.parent,ninja.parent)))+':'+os.environ['PATH'],LD_LIBRARY_PATH=str(tools/'usr/lib/aarch64-linux-gnu'),CC=str(llvm/'clang'),CXX=str(llvm/'clang++'),CMAKE_BUILD_PARALLEL_LEVEL='8',VCPKG_MAX_CONCURRENCY='8',VCPKG_DISABLE_METRICS='1',VCPKG_FORCE_SYSTEM_BINARIES='1')
def sha(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def run(name,args,cwd=root):
 args=list(map(str,args));stamp=str(time.time_ns());p=logs/(name+'-'+stamp)
 p.with_suffix('.command.json').write_text(json.dumps(dict(argv=args,cwd=str(cwd)),indent=2)+'\n')
 with p.with_suffix('.log').open('w') as f:result=subprocess.run(args,cwd=cwd,stdout=f,stderr=subprocess.STDOUT)
 p.with_suffix('.status').write_text(str(result.returncode)+'\n')
 if result.returncode:raise SystemExit(f'{name} failed ({result.returncode}); retained {p.with_suffix(".log")}')
 return p.with_suffix('.log')
run('uname',['uname','-a'])
archive=root/'sources/ladybird-197c851.tar.gz';assert sha(archive)==source_sha
# Install signed distro packages only in the explicitly authorized isolated VM.
packages=['build-essential','autoconf','autoconf-archive','automake','libtool','pkg-config','curl','git','python3-venv','ccache','nasm','qt6-base-dev','qt6-tools-dev-tools','qt6-wayland','fonts-liberation2','libdrm-dev','libgl1-mesa-dev','zip','unzip','tar','libpulse-dev','bison','flex','rsync','ca-certificates','libedit2','libxml2','libffi8','libzstd1','libtinfo6','xserver-xorg-core','xserver-xorg-video-fbdev','xserver-xorg-input-libinput','xinit','openbox','x11-utils','xdotool','fonts-liberation','x11-xserver-utils']
apt_marker=logs/'apt-complete.json'
if not apt_marker.exists():
 run('apt-config',['apt-config','dump']);run('apt-update',['sudo','-n','apt-get','update']);run('apt-install',['sudo','-n','env','DEBIAN_FRONTEND=noninteractive','apt-get','install','-y',*packages])
 apt_marker.write_text(json.dumps(dict(packages=packages,signed_distro_apt=True),indent=2)+'\n')
run('dpkg-inventory',['dpkg-query','-W']);run('apt-policy',['apt-cache','policy',*packages])
assert sha(llvm/'clang++')=='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
run('compiler',[llvm/'clang++','--version']);run('cmake',[cmake,'--version']);run('ninja',[ninja,'--version']);run('compiler-ldd',['ldd',llvm/'clang++'])
source=root/'sources'/('ladybird-'+commit)
if not source.exists():
 with tarfile.open(archive,'r:gz') as tar:tar.extractall(root/'sources',filter='data')
assert json.loads((source/'vcpkg.json').read_text())['builtin-baseline']==baseline
vcpkg=root/'vcpkg'
if not vcpkg.exists():run('vcpkg-clone',['git','clone','--filter=blob:none','--no-checkout','https://github.com/microsoft/vcpkg.git',vcpkg])
run('vcpkg-checkout',['git','checkout','--detach',baseline],vcpkg);run('vcpkg-head',['git','rev-parse','HEAD'],vcpkg)
if not (vcpkg/'vcpkg').exists():run('vcpkg-bootstrap',[vcpkg/'bootstrap-vcpkg.sh','-disableMetrics'])
run('vcpkg-version',[vcpkg/'vcpkg','version'])
recipe=root/'recipe';triplets=recipe/'triplets';triplets.mkdir(exist_ok=True)
chainload=recipe/'clang19-linux.cmake';chainload.write_text(f'set(CMAKE_C_COMPILER "{llvm / "clang"}" CACHE FILEPATH "" FORCE)\nset(CMAKE_CXX_COMPILER "{llvm / "clang++"}" CACHE FILEPATH "" FORCE)\nset(CMAKE_C_FLAGS_INIT "-march=armv8-a")\nset(CMAKE_CXX_FLAGS_INIT "-march=armv8-a")\ninclude("{vcpkg / "scripts/toolchains/linux.cmake"}")\n')
(triplets/'arm64-linux-release.cmake').write_text('set(VCPKG_TARGET_ARCHITECTURE arm64)\nset(VCPKG_CRT_LINKAGE dynamic)\nset(VCPKG_LIBRARY_LINKAGE static)\nset(VCPKG_CMAKE_SYSTEM_NAME Linux)\nset(VCPKG_BUILD_TYPE release)\n'+f'set(VCPKG_CHAINLOAD_TOOLCHAIN_FILE "{chainload}")\n')
# WebGL feature selection is resolved/pinned by parent before this script is run.
profile=json.loads((recipe/'profile.json').read_text());assert profile['engine_revision']==commit
flags=['-DPKG_CONFIG_EXECUTABLE=/usr/bin/pkg-config','-DCMAKE_SYSTEM_PROCESSOR=aarch64','-DCMAKE_BUILD_TYPE=Release','-DENABLE_LTO_FOR_RELEASE=OFF','-DBUILD_SHARED_LIBS=OFF','-DBUILD_TESTING=OFF','-DENABLE_GUI_TARGETS=ON','-DENABLE_QT=ON','-DENABLE_ADDRESS_SANITIZER=OFF','-DENABLE_MEMORY_SANITIZER=OFF','-DENABLE_UNDEFINED_SANITIZER=OFF','-DCMAKE_C_COMPILER='+str(llvm/'clang'),'-DCMAKE_CXX_COMPILER='+str(llvm/'clang++'),'-DCMAKE_MAKE_PROGRAM='+str(ninja),'-DCMAKE_TOOLCHAIN_FILE='+str(vcpkg/'scripts/buildsystems/vcpkg.cmake'),'-DVCPKG_TARGET_TRIPLET=arm64-linux-release','-DVCPKG_HOST_TRIPLET=arm64-linux-release','-DVCPKG_OVERLAY_TRIPLETS='+str(triplets),'-DVCPKG_OVERLAY_PORTS='+str(recipe/'ports'),'-DVCPKG_CHAINLOAD_TOOLCHAIN_FILE='+str(chainload)]
for patch in profile.get('patches',[]):
 file=recipe/patch['path'];assert sha(file)==patch['sha256']
 marker=logs/('applied-'+patch['sha256']+'.json')
 if not marker.exists():
  run('source-patch',['patch','--batch','--fuzz=0','-p1','-i',file],source)
  marker.write_text(json.dumps(patch,indent=2)+'\n')
flags+=profile.get('cmake_flags',[])
run('configure',[cmake,'-S',source,'-B',root/'build','-G','Ninja',*flags]);run('build',[cmake,'--build',root/'build','--parallel','8'])
run('vcpkg-installed',[vcpkg/'vcpkg','list','--x-install-root='+str(root/'build/vcpkg_installed')])
cache=(root/'build/CMakeCache.txt').read_text();assert 'ENABLE_WEBGL:BOOL=OFF' in cache and 'ENABLE_LTO_FOR_RELEASE:BOOL=OFF' in cache
commands=json.loads((root/'build/compile_commands.json').read_text())
for library in ('LibJS','LibWeb'):
 row=next(row for row in commands if '/Libraries/'+library+'/' in row['file'])
 command=row.get('command',' '.join(row.get('arguments',[])))
 assert '-O3' in command and '-flto' not in command and '-mtp=el1' not in command and 'aarch64-unknown-aluminos' not in command,command
run('browser-ldd',['ldd',root/'build/bin/Ladybird'])
artifacts={str(p.relative_to(root)):sha(p) for p in (root/'build').rglob('*') if p.is_file() and (p.name in ('Ladybird','ladybird','WebContent','RequestServer','ImageDecoder','WebWorker','SQLServer','WebDriver') or p.name in ('CMakeCache.txt','compile_commands.json','vcpkg.json','vcpkg-lock.json'))}
downloads={str(p.relative_to(vcpkg)):dict(bytes=p.stat().st_size,sha256=sha(p)) for p in (vcpkg/'downloads').glob('*') if p.is_file()}
(logs/'download-identities.json').write_text(json.dumps(downloads,indent=2)+'\n')
(logs/'build-identity.json').write_text(json.dumps(dict(engine_commit=commit,source_archive_sha256=source_sha,vcpkg_commit=baseline,compiler_sha256=sha(llvm/'clang++'),stdlib='Ubuntu default libstdc++ (inventory retained), different from AluminOS libc++19.1.1',profile=profile,artifacts=artifacts),indent=2)+'\n')
print('GENUINE_LINUX_BUILD_COMPLETE',root/'build')
