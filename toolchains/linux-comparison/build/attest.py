#!/usr/bin/env python3
"""Post-build read-only source/tool/ELF/config attestation in the Linux VM."""
import hashlib,json,os,platform,subprocess,sys,tarfile
from pathlib import Path
root=Path(sys.argv[1]).resolve();assert platform.machine()=='aarch64';logs=root/'logs';source=root/'sources/ladybird-197c851802f23cf956800d8dfe5083e18a424490';build=root/'build'
def sha(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
expected={'Libraries/LibWeb/CMakeLists.txt','Libraries/LibWeb/HTML/HTMLCanvasElement.cpp','Libraries/LibWeb/HTML/HTMLCanvasElement.h','Libraries/LibWeb/HTML/OffscreenCanvas.cpp','Libraries/LibWeb/HTML/OffscreenCanvas.h','Meta/CMake/libweb_generators.cmake','Libraries/LibWebView/Plugins/FontPlugin.cpp'}
changes={};count=0
with tarfile.open(root/'sources/ladybird-197c851.tar.gz','r:gz') as archive:
 for member in archive:
  if not member.isfile():continue
  name=member.name.split('/',1)[1];stream=archive.extractfile(member);before=hashlib.file_digest(stream,'sha256').hexdigest();after=sha(source/name);count+=1
  if before!=after:changes[name]=dict(before=before,after=after)
assert set(changes)==expected,changes
cache=(build/'CMakeCache.txt').read_text();system=(build/'CMakeFiles/3.30.5/CMakeSystem.cmake').read_text()
for key,value in [('CMAKE_BUILD_TYPE','Release'),('ENABLE_LTO_FOR_RELEASE','OFF'),('BUILD_SHARED_LIBS','OFF'),('BUILD_TESTING','OFF'),('ENABLE_WEBGL','OFF'),('ENABLE_QT','ON'),('ENABLE_GUI_TARGETS','ON')]:
 assert any(line.startswith(key+':') and line.endswith('='+value) for line in cache.splitlines()),key
assert 'set(CMAKE_CROSSCOMPILING "OFF")' in system and 'set(CMAKE_SYSTEM_PROCESSOR "aarch64")' in system
commands=json.loads((build/'compile_commands.json').read_text());selected={}
for library in ('LibJS','LibWeb','LibWebView'):
 row=next(row for row in commands if '/Libraries/'+library+'/' in row['file']);command=row.get('command',' '.join(row.get('arguments',[])))
 assert '-O3' in command and '-flto' not in command and '-mtp=el1' not in command and 'aarch64-unknown-aluminos' not in command,command
 if library!='LibJS':assert '-DLADYBIRD_NO_WEBGL' in command,command
 selected[library]=row
bins={}
for name in ('Ladybird','WebContent','RequestServer','ImageDecoder','WebWorker','WebDriver'):
 p=build/('bin' if name in ('Ladybird','WebDriver') else 'libexec')/name;assert p.is_file(),p
 header=subprocess.check_output(['readelf','-h',p],text=True);assert 'AArch64' in header,header
 interpreter=subprocess.check_output(['readelf','-l',p],text=True);assert '/lib/ld-linux-aarch64.so.1' in interpreter,interpreter
 linked=subprocess.run(['ldd',p],text=True,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,env={key:value for key,value in os.environ.items() if key!='LD_LIBRARY_PATH'});assert linked.returncode==0 and 'not found' not in linked.stdout,linked.stdout
 (logs/(name+'-elf.log')).write_text(header+interpreter);(logs/(name+'-ldd.log')).write_text(linked.stdout)
 bins[name]=dict(path=str(p),sha256=sha(p),bytes=p.stat().st_size)
assert subprocess.check_output(['git','-C',root/'vcpkg','rev-parse','HEAD'],text=True).strip()=='2fa7118fb2ce0c27ab73e08ab1991f4cb67af880'
(logs/'dpkg-final.log').write_text(subprocess.check_output(['dpkg-query','-W'],text=True))
profile=json.loads((root/'recipe/profile.json').read_text());overlay=json.loads((root/'recipe/vcpkg-make-overlay.lock.json').read_text())
helper=root/'build/vcpkg_installed/arm64-linux-release/share/vcpkg-make/vcpkg_make_common.cmake';assert sha(helper)==overlay['after_sha256']
report=dict(architecture='aarch64',runtime_ld_library_path='explicitly unset for every ldd',source_archive_sha256=sha(root/'sources/ladybird-197c851.tar.gz'),source_original_files_checked=count,changed_source_files=changes,profile=profile,build_tool_overlay=overlay,selected_engine_commands=selected,cache_sha256=sha(build/'CMakeCache.txt'),compile_commands_sha256=sha(build/'compile_commands.json'),cmake_system=system,binaries=bins,recipe={str(p.relative_to(root/'recipe')):sha(p) for p in (root/'recipe').rglob('*') if p.is_file()},tool_binaries={str(p.relative_to(root)):sha(p) for p in (root/'tools/host/usr/lib/llvm-19/bin/clang++',root/'tools/host/python/cmake/data/bin/cmake',root/'tools/host/python/ninja/data/bin/ninja',root/'vcpkg/vcpkg')},execution_claim='ELF/config/source/link closure only; parent verifies actual guest rendering/input/benchmark')
(logs/'attestation.json').write_text(json.dumps(report,indent=2)+'\n');print(json.dumps(dict(binaries=bins,source_files_checked=count,changed_sources=list(changes)),indent=2))
