#!/usr/bin/env python3
"""Cross-build libpsl's static library and builtin data for the isolated SDK."""
import argparse
import json
import os
import platform
from pathlib import Path
import shutil
import socket
import subprocess
import time
import sys
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from input_cache import digest as sha

if __name__ == '__main__':
    if socket.gethostname().split('.')[0] != 'lunarempire':
        raise SystemExit('Build on Mind only')
    p = argparse.ArgumentParser(description=__doc__)
    for name in ('source','sdk','work'):p.add_argument('--'+name,type=Path,required=True)
    a=p.parse_args();source,sdk,work=(getattr(a,n).resolve() for n in ('source','sdk','work'))
    expected=next(line.split()[0] for line in Path(__file__).with_name('dependencies.lock').read_text().splitlines() if ' libpsl.tar.gz ' in line)
    if (source/'.aluminos-source-sha256').read_text().strip()!=expected:raise ValueError('unverified libpsl source')
    work.mkdir(parents=True,exist_ok=True)
    llvm=sdk/'host/usr/lib/llvm-19/bin';sysroot=sdk/'sysroots/x86_64'
    env=dict(os.environ,ALUMINOS_LLVM=str(llvm),PATH=str(sdk/'link-driver')+':'+str(llvm)+':/usr/bin:/bin',PYTHONPATH=str(sdk/'host/python'),LD_LIBRARY_PATH=str(sdk/('host/usr/lib/' + platform.machine() + '-linux-gnu')),
        PKG_CONFIG_SYSROOT_DIR=str(sysroot),PKG_CONFIG_LIBDIR=str(sysroot/'usr/lib/pkgconfig'),PKG_CONFIG_PATH='')
    for key in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH','CFLAGS','CXXFLAGS','CPPFLAGS','LDFLAGS'):env.pop(key,None)
    flags=['--target=x86_64-unknown-aluminos','--sysroot='+str(sysroot),'-D__aluminos__=1','-D_GNU_SOURCE=1',
        '-ffreestanding','-fno-stack-protector','-fno-pic','-fno-pie','-mno-red-zone','-mcmodel=kernel','-ftls-model=local-exec',
        '-ffunction-sections','-fdata-sections']
    symbols=subprocess.check_output([str(llvm/'llvm-nm'),'--defined-only','--format=posix',str(sysroot/'usr/lib/libc.a')],env=env,text=True)
    defined={s[0] for line in symbols.splitlines() if len(s:=line.split())>=3 and s[1] in ('T','W')}
    checks=['alloca','strndup','clock_gettime','fmemopen','nl_langinfo']
    verified=[name for name in checks if name in defined]
    cross=work/'native.ini'
    cross.write_text('\n'.join(['[binaries]',
        'c = '+repr([str(llvm/'clang'),*flags]),
        'cpp = '+repr([str(llvm/'clang++'),*flags,'-nostdinc++','-isystem'+str(sysroot/'usr/include/c++/v1'),'-fno-exceptions']),
        'ar = '+repr(str(llvm/'llvm-ar')), "pkg-config = '/usr/bin/pkg-config'", '[host_machine]',
        "system = 'aluminos'", "cpu_family = 'x86_64'", "cpu = 'x86_64'", "endian = 'little'", '[properties]',
        'needs_exe_wrapper = true',*[f'has_function_{name} = true' for name in verified],
        '[built-in options]',"default_library = 'static'",'b_staticpic = false',"c_args = ['-O2']","cpp_args = ['-O2']",
        "c_link_args = "+repr(['-nostdlib', '-static', '-fuse-ld=lld', '-Wl,-e,main', '-L'+str(sysroot/'usr/lib')]),
        "cpp_link_args = "+repr(['-nostdlib', '-static', '-fuse-ld=lld', '-Wl,-e,main', '-L'+str(sysroot/'usr/lib')])])+ '\n')
    build=work/'build';stamp=str(time.time_ns());steps=[]
    setup=['python3','-m','mesonbuild.mesonmain','setup']
    if (build/'meson-private/coredata.dat').exists():setup+=['--reconfigure']
    commands=[setup+[str(build),str(source),'--cross-file',str(cross),'--wrap-mode=nodownload','--prefix=/usr','--libdir=lib','-Druntime=libicu','-Dtests=false','-Ddocs=false'],
        ['ninja','-C',str(build),'-j','4','src/libpsl.a']]
    for index,cmd in enumerate(commands):
        log=work/(stamp+'-'+str(index)+'.log')
        with log.open('w') as f:status=subprocess.run(cmd,env=env,stdout=f,stderr=subprocess.STDOUT).returncode
        steps.append(dict(command=cmd,exit_code=status,log=str(log)))
        (work/(stamp+'.json')).write_text(json.dumps(dict(source_sha256=expected,verified_functions=verified,steps=steps),indent=2)+'\n')
        if status:raise SystemExit('libpsl build failed: '+str(log))
    pairs=[(build/'src/libpsl.a',sysroot/'usr/lib/libpsl.a'),(build/'include/libpsl.h',sysroot/'usr/include/libpsl.h'),
        (build/'meson-private/libpsl.pc',sysroot/'usr/lib/pkgconfig/libpsl.pc'),
        (source/'COPYING',sysroot/'usr/share/licenses/libpsl/COPYING'),
        (source/'list/public_suffix_list.dat',sysroot/'usr/share/licenses/libpsl/public_suffix_list.dat')]
    installed=[]
    for origin,destination in pairs:
        destination.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(origin,destination)
        installed.append(dict(path=str(destination),sha256=sha(destination)))
    (work/'installed.json').write_text(json.dumps(installed,indent=2)+'\n')
    print('Installed native libpsl: '+str(work/'installed.json'))
