#!/usr/bin/env python3
"""Isolated OS/interface derivative: every Ladybird archive stays identical."""
import argparse, importlib.util, hashlib, json, os, re, shlex, shutil, socket, subprocess
from pathlib import Path

def sha(p):
    with p.open('rb') as f: return hashlib.file_digest(f, 'sha256').hexdigest()
def write(p, obj): p.write_text(json.dumps(obj, indent=2)+'\n')
def once(text, old, new):
    assert text.count(old)==1, old
    return text.replace(old,new,1)

def main():
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument('output',type=Path);ap.add_argument('id')
    ap.add_argument('--parent-root',type=Path,default=Path('/home/crab/Projects/AluminOS-closure15-normal01'))
    ap.add_argument('--parent-sha256',default='38982b438c58e4862831530b2f6c80b88a9043310fef0fe4c4ad2043c145235b')
    ap.add_argument('--profile',action='store_true')
    ap.add_argument('--mutex',action='store_true')
    ap.add_argument('--memcmp',action='store_true')
    ap.add_argument('--thread-smoke',action='store_true')
    ap.add_argument('--allocation-smoke',action='store_true')
    ap.add_argument('--allocation-fastpath',action='store_true')
    ap.add_argument('--boundary-lto',action='store_true')
    ap.add_argument('--allocator-lto',action='store_true')
    ap.add_argument('--large-cache',action='store_true')
    ap.add_argument('--large-cache-smoke',action='store_true')
    ap.add_argument('--constant-allocator',action='store_true')
    ap.add_argument('--working-set-smoke',action='store_true')
    ap.add_argument('--clock-smoke',action='store_true')
    ap.add_argument('--memory-latency-smoke',action='store_true')
    ap.add_argument('--mimalloc-smoke',action='store_true')
    ap.add_argument('--rpmalloc-smoke',action='store_true')
    ap.add_argument('--jemalloc-smoke',action='store_true')
    ap.add_argument('--jemalloc-replacement',action='store_true')
    ap.add_argument('--rpmalloc-replacement',action='store_true')
    ap.add_argument('--rpmalloc-api-smoke',action='store_true')
    ap.add_argument('--mimalloc-replacement',action='store_true')
    ap.add_argument('--mimalloc-prefetch',action='store_true')
    ap.add_argument('--mimalloc-diagnostics',action='store_true')
    ap.add_argument('--string-profile',action='store_true')
    a=ap.parse_args()
    assert a.profile or a.mutex or a.memcmp or a.thread_smoke or a.allocation_smoke or a.allocation_fastpath or a.string_profile or a.large_cache or a.large_cache_smoke or a.constant_allocator or a.working_set_smoke or a.clock_smoke or a.memory_latency_smoke or a.mimalloc_smoke or a.rpmalloc_smoke or a.rpmalloc_api_smoke or a.jemalloc_smoke
    assert socket.gethostname().split('.')[0]=='spark-a862'
    assert re.fullmatch('[A-Za-z0-9_-]+',a.id)
    assert not (a.profile and a.string_profile)
    assert not a.boundary_lto or a.allocation_fastpath, '--boundary-lto requires --allocation-fastpath'
    assert not a.allocator_lto or (a.mimalloc_replacement and a.boundary_lto), '--allocator-lto requires --mimalloc-replacement and --boundary-lto'
    assert not a.mimalloc_diagnostics or a.mimalloc_replacement
    assert not a.mimalloc_prefetch or a.mimalloc_replacement
    assert not a.mimalloc_replacement or (a.allocation_fastpath and a.constant_allocator and not a.mimalloc_smoke), 'replacement requires fastpath/constant facade and separate acceptance hook'
    assert not (a.rpmalloc_replacement and (a.mimalloc_replacement or a.mimalloc_smoke or a.rpmalloc_smoke))
    assert not a.rpmalloc_replacement or (a.allocation_fastpath and a.constant_allocator)
    assert not a.rpmalloc_api_smoke or a.rpmalloc_replacement
    assert not a.jemalloc_replacement or (a.allocation_fastpath and a.constant_allocator and not a.rpmalloc_replacement and not a.mimalloc_replacement)
    root=a.parent_root.resolve(strict=True);work=root/'work';parent=root/'trial-bundle'
    assert re.fullmatch('[0-9a-f]{64}',a.parent_sha256)
    assert sha(parent/'descriptor.json')==a.parent_sha256
    descriptor=json.loads((parent/'descriptor.json').read_text())
    arm_isa=descriptor.get('arm_isa','armv8-a')
    assert arm_isa in ('armv8-a','armv8-a+lse')
    assert descriptor['schema']==(2 if 'arm_isa' in descriptor else 1)
    for r in descriptor['archives']+descriptor['evidence']+[descriptor['bridge'],descriptor['resources']]:
        assert sha(parent/r['name'])==r['sha256'],r['name']
    out=a.output.absolute();assert not out.exists() and not out.resolve().is_relative_to(root)
    out.mkdir();recipe=out/'recipe';shutil.copytree(Path(__file__).resolve().parent,recipe)
    if a.allocation_smoke or a.allocation_fastpath:
        shutil.copytree(Path(__file__).resolve().parent.parent/'libc-allocation',recipe/'libc-allocation')
    if a.large_cache or a.large_cache_smoke:
        shutil.copytree(Path(__file__).resolve().parent.parent/'libc-large-cache',recipe/'libc-large-cache')
    if a.working_set_smoke:
        shutil.copytree(Path(__file__).resolve().parent.parent/'libc-working-set',recipe/'libc-working-set')
    if a.clock_smoke:
        shutil.copytree(Path(__file__).resolve().parent.parent/'libc-clock-probe',recipe/'libc-clock-probe')
    if a.memory_latency_smoke:
        shutil.copytree(Path(__file__).resolve().parent.parent/'libc-memory-latency',recipe/'libc-memory-latency')
    if a.mimalloc_smoke or a.mimalloc_replacement:
        shutil.copytree(Path(__file__).resolve().parent.parent/'libc-mimalloc',recipe/'libc-mimalloc')
        upstream=Path(__file__).resolve().parents[3]/'tests/runtime-performance/allocator/alternatives/mimalloc-v2.5.2.tar.gz'
        shutil.copyfile(upstream,recipe/'libc-mimalloc/mimalloc-v2.5.2.tar.gz')
    if a.mimalloc_replacement or a.rpmalloc_replacement or a.jemalloc_replacement:
        shutil.copytree(Path(__file__).resolve().parent.parent/'libc-mimalloc-replacement',recipe/'libc-mimalloc-replacement')
    if a.string_profile:
        shutil.copytree(Path(__file__).resolve().parent.parent/'libc-string-profile',recipe/'libc-string-profile')
    if a.rpmalloc_smoke or a.rpmalloc_replacement:
        shutil.copytree(Path(__file__).resolve().parent.parent/'libc-rpmalloc',recipe/'libc-rpmalloc')
    if a.jemalloc_smoke or a.jemalloc_replacement:
        shutil.copytree(Path(__file__).resolve().parent.parent/'libc-jemalloc',recipe/'libc-jemalloc')
    if a.rpmalloc_replacement:
        shutil.copytree(Path(__file__).resolve().parent.parent/'libc-rpmalloc-replacement',recipe/'libc-rpmalloc-replacement')
    bundle=out/'trial-bundle';shutil.copytree(parent,bundle);bundle.chmod(0o755)
    for p in bundle.iterdir():p.chmod(0o644)
    objects=out/'objects';objects.mkdir();source=out/'source';source.mkdir()
    tools=work/'host/usr/lib/llvm-19/bin';assert sha(tools/'clang++')==descriptor['compiler_sha256']
    os.environ['LD_LIBRARY_PATH']=str(work/'host/usr/lib/aarch64-linux-gnu')
    commands=[];changes=[];replacement_flags=[];replacement_prepared=None
    boundary_inputs=[];boundary_report=None
    boundary_sources={'options/internal/generic/allocator.cpp','options/ansi/generic/stdlib.cpp','options/internal/generic/global-config.cpp'}
    allocator_lto_sources={'mimalloc/src/static.c','libc-mimalloc-replacement/initialize.cpp','libc-mimalloc-replacement/bootstrap-services.cpp'}
    linker_pin='450e6d6733bcabacc2c8b9687d2c1b1f9ad55371ac4a3729d2283f7de0624aa6'
    if a.boundary_lto: assert sha(tools/'ld.lld')==linker_pin

    def run(args,cwd=out,capture=None):
        r=dict(argv=list(map(str,args)),cwd=str(cwd));commands.append(r);write(out/'commands.json',commands)
        c=subprocess.run(r['argv'],cwd=cwd,stdout=subprocess.PIPE if capture else None,stderr=subprocess.STDOUT if capture else None,text=bool(capture))
        if capture:
            capture.write_text(c.stdout);r['output']=str(capture);r['output_sha256']=sha(capture)
        r['status']=c.returncode;write(out/'commands.json',commands);c.check_returncode()
        return c.stdout
    def compile_file(db,suffix,src,obj,extra=(),trailing=(),language_c=False):
        rows=[r for r in json.loads(db.read_text()) if r['file'].endswith(suffix)];assert len(rows)==1,suffix
        r=rows[0];args=r.get('arguments') or shlex.split(r['command']);assert sha(Path(args[0]))==descriptor['compiler_sha256']
        assert [v for v in args if v.startswith(('-march=', '-mcpu='))]==['-march='+arm_isa], 'parent command ISA differs from artifact requirement'
        flags=[];i=1
        while i<len(args):
            if args[i] in ('-c','-o','-MQ','-MF','-MT'):i+=2
            elif args[i] in ('-MD','-MMD'):i+=1
            else:flags.append(args[i]);i+=1
        assert '-mno-strict-align' in flags and '-mstrict-align' not in flags
        if language_c:
            flags=[f for f in flags if not (f.startswith('-std=') or f in ('-fno-rtti','-fno-exceptions','-nostdinc++','-Wno-vla-cxx-extension'))]
        original=(Path(r['directory'])/r['file']).resolve()
        run([args[0],*replacement_flags,'-I'+str(recipe),'-I'+str(original.parent),*extra,*flags,*trailing,'-ffunction-sections','-fdata-sections','-MD','-MF',str(obj)+'.d','-c',src,'-o',obj],r['directory'])
    libc=work/'native-source/mlibc';libdb=work/'build/aarch64-libc/compile_commands.json'
    def build_jemalloc():
        jecombined=objects/'jemalloc-private.o'
        if jecombined.exists(): return jecombined
        assert arm_isa == 'armv8-a', 'private probe is pinned to baseline ISA'
        private = Path('/home/crab/Projects/AluminOS-jemalloc-native-compile01/attempt07')
        private_manifest=private/'hashes.json'
        assert sha(private_manifest)=='c5afa3032bb2e0d8bf228005cb02b4bc0ad35ca6044e8d5dafdd3e3593783c7c'
        for name,expected in json.loads(private_manifest.read_text()).items():
            if name.startswith('prepared/jemalloc-5.3.0/include/'):
                assert sha(private/name)==expected,name
        archive = private/'libaluminos-jemalloc-private.a'
        assert sha(archive) == 'c54d5be4ad762f4bb88427d9392720222403a52dd988b608a98f89d06cb2787a'
        jeobjects=objects/'jemalloc';jeobjects.mkdir()
        run([tools/'llvm-ar','x',archive],jeobjects)
        # Rebuild only the owned page adapter to expose diagnostic backing
        # counters. The pinned allocator algorithm objects remain unchanged.
        jeroot=private/'prepared/jemalloc-5.3.0'
        compile_file(libdb,'/options/internal/generic/allocator.cpp',recipe/'libc-jemalloc/native-pages.c',jeobjects/'pages.o',
            ['-I'+str(jeroot/'include'),'-I'+str(recipe/'libc-jemalloc')],
            trailing=['-x','c','-std=c11']+(['-DALUMINOS_JEMALLOC_BACKING_PROBE=1'] if a.jemalloc_smoke else []),language_c=True)
        jecombined=objects/'jemalloc-private.o'
        run([tools/'ld.lld','-r','-o',jecombined,*sorted(jeobjects.glob('*.o'))])
        changes.append(dict(path='private jemalloc platform archive',header_manifest_sha256=sha(private_manifest),parent_archive_sha256=sha(archive),object_sha256=sha(jecombined),backing_probe=a.jemalloc_smoke,source_sha256=sha(recipe/'libc-jemalloc/native-pages.c')))
        return jecombined

    if a.mimalloc_replacement:
        replacement_prepared=out/'mimalloc-source'
        run(['python3',recipe/'libc-mimalloc/prepare.py',recipe/'libc-mimalloc/mimalloc-v2.5.2.tar.gz',replacement_prepared]+(['--prefetch-next'] if a.mimalloc_prefetch else []))
        overlay=out/'allocator-overlay/include'
        run(['python3',recipe/'libc-mimalloc-replacement/prepare.py',work/'accepted-allocator-overlay/include/mlibc/allocator.hpp',overlay/'mlibc/allocator.hpp'])
        replacement_flags=['-I'+str(overlay),'-I'+str(replacement_prepared/'mimalloc-2406cc5f3ab6d6e54fe560cdd66fa46eee775312/include')]
    if a.rpmalloc_replacement:
        replacement_prepared=out/'rpmalloc-source'
        run(['python3',recipe/'libc-rpmalloc/prepare.py',recipe/'libc-rpmalloc/rpmalloc-2.0.1.tar.gz',replacement_prepared])
        overlay=out/'allocator-overlay/include'
        run(['python3',recipe/'libc-rpmalloc-replacement/prepare.py',work/'accepted-allocator-overlay/include/mlibc/allocator.hpp',overlay/'mlibc/allocator.hpp'])
        replacement_flags=['-I'+str(overlay),'-I'+str(replacement_prepared/'rpmalloc-beef233c176b235587c0145f765e4316e5ca60d1/rpmalloc')]
    if a.jemalloc_replacement:
        replacement_prepared=Path('/home/crab/Projects/AluminOS-jemalloc-native-compile01/attempt07/prepared')
        overlay=out/'allocator-overlay/include'
        run(['python3',recipe/'libc-jemalloc/prepare-interface.py',work/'accepted-allocator-overlay/include/mlibc/allocator.hpp',overlay/'mlibc/allocator.hpp'])
        replacement_flags=['-I'+str(overlay),'-I'+str(recipe/'libc-jemalloc')]
    def replace_libc(relative,expected,transform):
        old=libc/relative;assert sha(old)==expected,relative
        new=source/relative;new.parent.mkdir(parents=True,exist_ok=True);new.write_text(transform(old.read_text()))
        member=relative.replace('/','_')+'.o';obj=objects/member
        names=subprocess.check_output([tools/'llvm-ar','t',parent/'libc.a'],text=True).splitlines();assert names.count(member)==1,member
        compile_file(libdb,'/'+relative,new,obj)
        if a.boundary_lto and relative in boundary_sources:
            bitcode=objects/(member+'.bc')
            compile_file(libdb,'/'+relative,new,bitcode,trailing=['-flto=full'])
            boundary_inputs.append(dict(path=relative,source_sha256=sha(old),transformed_sha256=sha(new),member=member,object=str(obj),object_sha256=sha(obj),bitcode=str(bitcode),bitcode_sha256=sha(bitcode)))
        else:
            run([tools/'llvm-ar','rD',bundle/'libc.a',obj])
        changes.append(dict(path=relative,source_sha256=sha(old),transformed_sha256=sha(new),archive='libc.a',member=member,object_sha256=sha(obj),boundary_lto_input=bool(a.boundary_lto and relative in boundary_sources)))
    if a.profile or a.allocation_fastpath:
        def stdlib(text):
            if a.allocation_fastpath:
                spec=importlib.util.spec_from_file_location("cold_debug",recipe/"libc-allocation/prepare-cold-debug.py")
                module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module)
                text=module.transform(text)
            if not a.profile: return text
            for anchor,cat,size in [
                ('void *malloc(size_t size) {','Malloc','size'),('void free(void *ptr) {','Free','0'),
                ('void *calloc(size_t count, size_t size) {','Calloc','(size && count > SIZE_MAX/size) ? 0 : count*size'),
                ('void *realloc(void *ptr, size_t size) {','Realloc','size'),
                ('void *aligned_alloc(size_t alignment, size_t size) {','AlignedAlloc','size'),
                ('int posix_memalign(void **out, size_t align, size_t size) {','PosixMemalign','size')]:
                text=once(text,anchor,anchor+'\n\tos_runtime_profile::Scope profile_scope(os_runtime_profile::Category::'+cat+', '+size+');')
            return '#include "allocation-profile.h"\n'+text
        replace_libc('options/ansi/generic/stdlib.cpp','a52e4382442876a60975860474abc1f81d5eb7cd3456a7dcd85fcf8f56438bff',stdlib)
    if a.profile:
        def sysdeps(text):
            for anchor,cat in [('int Sysdeps<FutexWait>::operator()(int *pointer, int expected, const struct timespec *time) {','FutexWait'),('int Sysdeps<FutexWake>::operator()(int *pointer, bool all) {','FutexWake')]:
                text=once(text,anchor,anchor+'\n    os_runtime_profile::Scope profile_scope(os_runtime_profile::Category::'+cat+', 0);')
            return '#include "allocation-profile.h"\n'+text
        replace_libc('sysdeps/aluminos/sysdeps.cpp','84b7d99f7ffa4f5bfb62804dc95b275b05d575f6ab2bbd43bf7c59d6cc243a93',sysdeps)
    if a.allocation_fastpath:
        generated=source/'lazy-getters'
        run(['python3',recipe/'libc-allocation/prepare-lazy-getters.py',libc,generated])
        replace_libc('options/internal/generic/global-config.cpp','f913c2f65146c61ac9fe9e65ef9b624a6673d3c5a909fc5fbf8a99206ec36808',lambda text:(generated/'global-config.cpp').read_text().replace('#include "boundary-lazy.hpp"','#include "'+str(generated/'boundary-lazy.hpp')+'"'))
    if a.allocation_fastpath or a.large_cache or a.constant_allocator:
        cache_module=None
        if a.large_cache:
            spec=importlib.util.spec_from_file_location('large_cache',recipe/'libc-large-cache/prepare.py')
            cache_module=importlib.util.module_from_spec(spec);spec.loader.exec_module(cache_module)
            assert cache_module.PIN=='49e9fafe787ac45fea47b3b5b5e4247a3c4ab82920c7d309ba30fb7e6c15deb1'
        def allocator(text):
            if a.allocation_fastpath:
                text=(generated/'allocator.cpp').read_text().replace('#include "boundary-lazy.hpp"','#include "'+str(generated/'boundary-lazy.hpp')+'"')
            if a.large_cache:
                text=cache_module.transform(text).replace('#include "lease-cache.hpp"','#include "'+str(recipe/'libc-large-cache/lease-cache.hpp')+'"')
            if a.constant_allocator:
                # Only the empty public facade becomes constant-initialized.
                # Its operations still obtain the original thread-local pool;
                # domain/pool initialization and debug allocator remain intact.
                declaration=('static constinit mlibc::boundary_lazy_eternal<MemoryAllocator> global_allocator;'
                             if a.allocation_fastpath else 'constinit mlibc::lazy_eternal<MemoryAllocator> global_allocator;')
                text=once(text,declaration,'static_assert(__is_empty(MemoryAllocator) && __is_trivially_constructible(MemoryAllocator) && __is_trivially_destructible(MemoryAllocator));\nstatic constinit MemoryAllocator global_allocator {};')
                text=once(text,'return global_allocator.get();','return global_allocator;')
            return text
        replace_libc('options/internal/generic/allocator.cpp','49e9fafe787ac45fea47b3b5b5e4247a3c4ab82920c7d309ba30fb7e6c15deb1',allocator)
    def materialize_boundary():
        nonlocal boundary_report
        expected_sources=boundary_sources | (allocator_lto_sources if a.allocator_lto else set())
        assert {r['path'] for r in boundary_inputs}==expected_sources
        assert len(boundary_inputs)==(6 if a.allocator_lto else 3)
        assert len({r['member'] for r in boundary_inputs})==len(boundary_inputs)
        evidence=out/'boundary-lto';evidence.mkdir()
        combined=objects/'libc-boundary-lto.o'
        baseline=evidence/'baseline.o'
        for target,inputs in [(baseline,[Path(r['object']) for r in boundary_inputs]),(combined,[Path(r['bitcode']) for r in boundary_inputs])]:
            run([tools/'ld.lld','-r','--lto-O3','--threads=2',*inputs,'-o',target])
            # llvm-readelf rejects bitcode: the archive receives a materialized ELF only.
            run([tools/'llvm-readelf','-h',target],capture=evidence/(target.stem+'-header.txt'))
        def public_symbols(obj,label):
            nm=run([tools/'llvm-nm','--defined-only','--extern-only','--format=posix',obj],capture=evidence/(label+'-nm.txt'))
            names={tuple(line.split()[:2]) for line in nm.splitlines() if line.strip()}
            table=run([tools/'llvm-readelf','-sW',obj],capture=evidence/(label+'-symbols.txt'))
            attributes=set()
            for line in table.splitlines():
                fields=line.split()
                if len(fields)>=8 and fields[0].endswith(':') and fields[0][:-1].isdigit():
                    _,value,size,kind,binding,visibility,index,name=fields[:8]
                    if binding!='LOCAL' and index!='UND': attributes.add((name,kind,binding,visibility))
            assert names and attributes, label
            return names,attributes
        union_names=set();union_attributes=set()
        for i,r in enumerate(boundary_inputs):
            names,attributes=public_symbols(Path(r['object']),'input-'+str(i))
            union_names.update(names);union_attributes.update(attributes)
        baseline_names,baseline_attributes=public_symbols(baseline,'baseline')
        lto_names,lto_attributes=public_symbols(combined,'lto')
        delta=dict(missing=sorted(union_names-lto_names),added=sorted(lto_names-union_names),
                   missing_attributes=sorted(union_attributes-lto_attributes),added_attributes=sorted(lto_attributes-union_attributes),
                   baseline_missing=sorted(union_names-baseline_names),baseline_added=sorted(baseline_names-union_names),
                   baseline_missing_attributes=sorted(union_attributes-baseline_attributes),baseline_added_attributes=sorted(baseline_attributes-union_attributes))
        write(evidence/'symbol-delta.json',delta)
        for label,obj in [('baseline',baseline),('lto',combined)]:
            run([tools/'llvm-readelf','-SW',obj],capture=evidence/(label+'-sections.txt'))
            run([tools/'llvm-readelf','-rW',obj],capture=evidence/(label+'-relocations.txt'))
        boundary_report=dict(linker=dict(path=str(tools/'ld.lld'),sha256=linker_pin),inputs=boundary_inputs,
                             members_removed=[r['member'] for r in boundary_inputs],member_added=combined.name,
                             object_sha256=sha(combined),symbol_delta=delta,
                             evidence={str(p.relative_to(out)):sha(p) for p in evidence.iterdir() if p.is_file()})
        write(out/'boundary-lto.json',boundary_report)
        assert not any(delta.values()), 'boundary LTO public symbol mismatch; see boundary-lto/symbol-delta.json'
        # All symbol checks precede removal of any input archive members.
        names=subprocess.check_output([tools/'llvm-ar','t',bundle/'libc.a'],text=True).splitlines()
        assert all(names.count(r['member'])==1 for r in boundary_inputs)
        assert combined.name not in names
        run([tools/'llvm-ar','d',bundle/'libc.a',*boundary_report['members_removed']])
        run([tools/'llvm-ar','rD',bundle/'libc.a',combined])
        names=subprocess.check_output([tools/'llvm-ar','t',bundle/'libc.a'],text=True).splitlines()
        assert names.count(combined.name)==1 and not any(r['member'] in names for r in boundary_inputs)
        changes.append(dict(path='OS boundary full LTO',archive='libc.a',**boundary_report))
    if a.boundary_lto and not a.allocator_lto:
        materialize_boundary()
    if a.mutex:
        replace_libc('options/internal/generic/threads.cpp','a7497b58bd8d89a24e8831347e62d282acc80ef73979c602e852de2e93725e40',lambda t:once(t,'&expected, this_tid | __mlibc_mutex::mutex_waiters_bit, false, __ATOMIC_ACQUIRE, __ATOMIC_ACQUIRE)','&expected, this_tid, false, __ATOMIC_ACQUIRE, __ATOMIC_ACQUIRE)'))
    if a.string_profile:
        spec=importlib.util.spec_from_file_location('string_profile',recipe/'libc-string-profile/prepare.py')
        string_module=importlib.util.module_from_spec(spec);spec.loader.exec_module(string_module)
        def counted(relative,text):
            return string_module.transform(relative,text.encode()).replace('#include "string-profile.h"','#include "'+str(recipe/'libc-string-profile/string-profile.h')+'"')
        for relative in ['options/internal/generic/essential.cpp','options/posix/generic/posix_string.cpp']:
            replace_libc(relative,string_module.SOURCES[relative][0],lambda text,relative=relative:counted(relative,text))
        counter=objects/'string-profile.o'
        compile_file(libdb,'/options/internal/generic/allocator.cpp',recipe/'libc-string-profile/string-profile.cpp',counter)
        run([tools/'llvm-ar','rD',bundle/'libc.a',counter])
        changes.append(dict(path='OS primitive diagnostic counters',object_sha256=sha(counter)))
    if a.memcmp or a.string_profile:
        def strings(text):
            if a.string_profile: text=counted('options/ansi/generic/string.cpp',text)
            anchor='int memcmp(const void *a, const void *b, size_t size) {'
            if a.memcmp:
                start=text.index(anchor);end=text.index('\n}\n',start)+3
                text=text[:start]+anchor+'\n\treturn aluminos_arm_compare_candidate(a,b,size);\n}\n'+text[end:]
                text='extern "C" int aluminos_arm_compare_candidate(const void*, const void*, __SIZE_TYPE__);\n'+text
            return text
        replace_libc('options/ansi/generic/string.cpp','8d2c60181c131c915c4d340367e083dfc9a8c71b41ed2b866435b479999c1c05',strings)
    if a.mimalloc_replacement or a.rpmalloc_replacement or a.jemalloc_replacement:
        # Every actual inline-facade consumer rebuilds with the same header.
        expected_consumers=json.loads((recipe/'libc-mimalloc-replacement/evidence/allocator-consumers.json').read_text())
        # A fresh ISA closure has different command paths/flags. Re-read its
        # actual dependency database; never transplant the old CDB identity.
        dependency_manifest=out/'allocator-rebuild-manifest.json'
        run(['python3',recipe/'libc-mimalloc-replacement/inspect-inputs.py',root,dependency_manifest])
        full=json.loads(dependency_manifest.read_text())
        records=[r for r in full['records'] if r['allocator_header_dependency']]
        consumers=dict(header_sha256=full['header_sha256'],count=len(records),records=records)
        assert sha(libdb)==full['cdb_sha256'] and consumers['count']==len(consumers['records'])==50
        assert {Path(r['output']).name:r['sha256'] for r in records}=={Path(r['output']).name:r['sha256'] for r in expected_consumers['records']}, 'allocator consumer/source closure changed'
        write(out/'allocator-consumers.json',consumers)
        for evidence_name in ('allocator-rebuild-manifest.json','allocator-consumers.json'):
            shutil.copyfile(out/evidence_name,bundle/evidence_name)
        assert consumers['header_sha256']==sha(work/'accepted-allocator-overlay/include/mlibc/allocator.hpp')
        cdb=json.loads(libdb.read_text())
        rebuilt={r['member'] for r in changes if r.get('archive')=='libc.a' and 'member' in r}
        names=subprocess.check_output([tools/'llvm-ar','t',parent/'libc.a'],text=True).splitlines()
        for row in consumers['records']:
            src=Path(row['source']);assert sha(src)==row['sha256'] and row['cdb'] in cdb
            relative=str(src.relative_to(libc));member=Path(row['output']).name
            assert names.count(member)==1
            if member in rebuilt: continue
            obj=objects/member
            compile_file(libdb,'/'+relative,src,obj)
            run([tools/'llvm-ar','rD',bundle/'libc.a',obj])
            changes.append(dict(path=relative,source_sha256=sha(src),archive='libc.a',member=member,object_sha256=sha(obj),allocator_header_rebuild=True))
        if a.mimalloc_replacement:
            prepared_root=replacement_prepared/'mimalloc-2406cc5f3ab6d6e54fe560cdd66fa46eee775312'
            macros=json.loads((recipe/'libc-mimalloc-replacement/bootstrap-defines.json').read_text())
            cflags=['-x','c','-std=c11','-DMI_STATIC_LIB','-DNDEBUG','-DMI_DEBUG=0','-DMI_SECURE=0','-DMI_USE_BUILTIN_THREAD_POINTER=0']+['-D'+k+'='+v for k,v in macros.items()]
            mi_object=objects/'mimalloc.o'
            compile_file(libdb,'/options/internal/generic/allocator.cpp',prepared_root/'src/static.c',mi_object,trailing=cflags,language_c=True)
            run([tools/'llvm-ar','rD',bundle/'libc.a',mi_object])
            if a.allocator_lto:
                src=prepared_root/'src/static.c';bitcode=objects/(mi_object.name+'.bc')
                compile_file(libdb,'/options/internal/generic/allocator.cpp',src,bitcode,trailing=[*cflags,'-flto=full'],language_c=True)
                boundary_inputs.append(dict(path='mimalloc/src/static.c',source_sha256=sha(src),member=mi_object.name,object=str(mi_object),object_sha256=sha(mi_object),bitcode=str(bitcode),bitcode_sha256=sha(bitcode)))
            for name in ['initialize.cpp','bootstrap-services.cpp']:
                src=recipe/'libc-mimalloc-replacement'/name;obj=objects/('mimalloc-'+name+'.o')
                compile_file(libdb,'/options/internal/generic/allocator.cpp',src,obj,trailing=['-DALUMINOS_MIMALLOC_DIAGNOSTIC=1'] if a.mimalloc_diagnostics else [])
                run([tools/'llvm-ar','rD',bundle/'libc.a',obj])
                if a.allocator_lto:
                    bitcode=objects/(obj.name+'.bc')
                    compile_file(libdb,'/options/internal/generic/allocator.cpp',src,bitcode,trailing=(['-DALUMINOS_MIMALLOC_DIAGNOSTIC=1'] if a.mimalloc_diagnostics else [])+['-flto=full'])
                    boundary_inputs.append(dict(path='libc-mimalloc-replacement/'+name,source_sha256=sha(src),member=obj.name,object=str(obj),object_sha256=sha(obj),bitcode=str(bitcode),bitcode_sha256=sha(bitcode)))
                changes.append(dict(path='libc-mimalloc-replacement/'+name,source_sha256=sha(src),archive='libc.a',member=obj.name,object_sha256=sha(obj),boundary_lto_input=a.allocator_lto))
        elif a.jemalloc_replacement:
            mi_object=build_jemalloc()
            run([tools/'llvm-ar','rD',bundle/'libc.a',mi_object])
        else:
            rp_root=replacement_prepared/'rpmalloc-beef233c176b235587c0145f765e4316e5ca60d1/rpmalloc'
            macros=json.loads((recipe/'libc-rpmalloc/bootstrap-defines.json').read_text())
            project=Path(__file__).resolve().parents[3]
            for name,src,is_c in [('rpmalloc',rp_root/'rpmalloc.c',True),('native',recipe/'libc-rpmalloc/native.c',True),('bootstrap-services',recipe/'libc-rpmalloc/bootstrap-services.cpp',False),('aligned',recipe/'libc-rpmalloc-replacement/aligned.c',True),('initialize',recipe/'libc-rpmalloc-replacement/initialize.cpp',False)]:
                flags=['-I'+str(rp_root)]
                if is_c: flags+=['-x','c','-std=c11','-DENABLE_OVERRIDE=0','-DENABLE_PRELOAD=0','-DENABLE_STATISTICS=0','-DENABLE_DECOMMIT=0','-DNDEBUG']
                if name in ('rpmalloc','native'):
                    # Reserve each span's VA; commit only pages the allocator uses.
                    flags[flags.index('-DENABLE_DECOMMIT=0')]='-DENABLE_DECOMMIT=1'
                    flags+=['-DALUMINOS_RPMALLOC_RESERVE_COMMIT=1']
                if name=='rpmalloc': flags+=['-D'+k+'='+v for k,v in macros.items()]
                obj=objects/('rpmalloc-'+name+'.o')
                extra=['-I'+str(project/'personality/libc/include')] if name in ('rpmalloc','native') else ()
                compile_file(libdb,'/options/internal/generic/allocator.cpp',src,obj,extra=extra,trailing=flags,language_c=is_c)
                run([tools/'llvm-ar','rD',bundle/'libc.a',obj])
                changes.append(dict(path='libc-rpmalloc/'+name,archive='libc.a',member=obj.name,source_sha256=sha(src),object_sha256=sha(obj)))
                if name in ('rpmalloc','native'):
                    runtime_header=(project/'personality/libc/include/aluminos/runtime-v1.h').resolve(strict=True)
                    changes[-1].update(runtime_header=str(runtime_header),runtime_header_sha256=sha(runtime_header))
            mi_object=objects/'rpmalloc-rpmalloc.o' # Shared provenance record below.
        bridge=work/'accepted-allocator-overlay/allocator-bridge.cpp'
        assert sha(bridge)=='986e21c76d4d183737d6d0009f7a916b9e8ac0de0461f94a40c3f7a420581ec4'
        compile_file(libdb,'/options/internal/generic/allocator.cpp',bridge,bundle/'allocator-bridge.o')
        changes.append(dict(path='OS allocator bridge',source_sha256=sha(bridge),object_sha256=sha(bundle/'allocator-bridge.o')))
        changes.append(dict(path='public libc allocator replacement',prepared_hashes_sha256=sha(replacement_prepared/'prepared-hashes.json'),header_sha256=sha(out/'allocator-overlay/include/mlibc/allocator.hpp'),consumer_manifest_sha256=sha(out/'allocator-consumers.json'),dependency_manifest_sha256=sha(dependency_manifest),object_sha256=sha(mi_object),engine_archives_unchanged=True))
    if a.allocator_lto:
        materialize_boundary()
    if a.profile or a.thread_smoke or a.allocation_smoke or a.string_profile or a.large_cache_smoke or a.working_set_smoke or a.clock_smoke or a.memory_latency_smoke or a.mimalloc_smoke or a.rpmalloc_smoke or a.rpmalloc_api_smoke or a.jemalloc_smoke:
        original=work/'entry/entry.cpp';assert sha(original)=='c23e8ef0372f7e959297027845030090d47416f58e23359c58f14454f18aa633'
        anchor='    return aluminos_browser_v1_quit_requested() ? ALUMINOS_BROWSER_ENTRY_STATE : last_status;'
        text=original.read_text();extras=[]
        if a.profile:
            text='#include "native-export.h"\n'+once(text,anchor,'    aluminos_os_runtime_profile_sample();\n'+anchor)
            extras.extend([recipe/'allocation-profile.cpp',recipe/'native-export.cpp'])
        if a.thread_smoke:
            start='extern "C" uint32_t aluminos_browser_entry_v1_start(uint8_t const* bytes, size_t length, uint32_t width, uint32_t height, uint64_t id)\n{\n    aluminos_browser_v1_assert_owner_thread();'
            text='#include <stdint.h>\nextern "C" uint32_t aluminos_os_runtime_mutex_smoke();\n'+once(text,start,start+'\n    if (aluminos_os_runtime_mutex_smoke()) return ALUMINOS_BROWSER_ENTRY_STATE;')
            extras.append(recipe/'thread-smoke.cpp')
        if a.allocation_smoke:
            start='extern "C" uint32_t aluminos_browser_entry_v1_start(uint8_t const* bytes, size_t length, uint32_t width, uint32_t height, uint64_t id)\n{\n    aluminos_browser_v1_assert_owner_thread();'
            text='#include <stdint.h>\nextern "C" uint32_t aluminos_libc_allocation_smoke();\n'+once(text,start,start+'\n    if (aluminos_libc_allocation_smoke()) return ALUMINOS_BROWSER_ENTRY_STATE;')
            hook=objects/'native-hooks.o'
            compile_file(libdb,'/options/internal/generic/allocator.cpp',recipe/'libc-allocation/native-hooks.cpp',hook)
            run([tools/'llvm-ar','rD',bundle/'libc.a',hook])
            changes.append(dict(path='OS allocation diagnostic hooks',object_sha256=sha(hook)))
            extras.append(recipe/'libc-allocation/entry-smoke.cpp')
        if a.large_cache_smoke:
            start='extern "C" uint32_t aluminos_browser_entry_v1_start(uint8_t const* bytes, size_t length, uint32_t width, uint32_t height, uint64_t id)\n{\n    aluminos_browser_v1_assert_owner_thread();'
            text='#include <stdint.h>\nextern "C" uint32_t aluminos_libc_large_cache_smoke();\n'+once(text,start,start+'\n    if (aluminos_libc_large_cache_smoke()) return ALUMINOS_BROWSER_ENTRY_STATE;')
            smoke=objects/'libc-large-cache-native-smoke.o'
            smoke_flags=['-DALUMINOS_CACHE_EXPECT_REUSE='+str(int(a.large_cache)),'-I'+str(work/'entry')]
            compile_file(libdb,'/options/internal/generic/allocator.cpp',recipe/'libc-large-cache/native-smoke.cpp',smoke,smoke_flags)
            run([tools/'llvm-ar','rD',bundle/'libc.a',smoke])
            changes.append(dict(path='libc-large-cache/native-smoke.cpp',source_sha256=sha(recipe/'libc-large-cache/native-smoke.cpp'),archive='libc.a',member=smoke.name,object_sha256=sha(smoke),flags=smoke_flags,expect_reuse=int(a.large_cache)))
        if a.working_set_smoke:
            start='extern "C" uint32_t aluminos_browser_entry_v1_start(uint8_t const* bytes, size_t length, uint32_t width, uint32_t height, uint64_t id)\n{\n    aluminos_browser_v1_assert_owner_thread();'
            text='#include <stdint.h>\nextern "C" uint32_t aluminos_libc_working_set_smoke();\n'+once(text,start,start+'\n    if (aluminos_libc_working_set_smoke()) return ALUMINOS_BROWSER_ENTRY_STATE;')
            smoke=objects/'libc-working-set-native-smoke.o'
            compile_file(libdb,'/options/internal/generic/allocator.cpp',recipe/'libc-working-set/native-smoke.cpp',smoke)
            run([tools/'llvm-ar','rD',bundle/'libc.a',smoke])
            changes.append(dict(path='libc-working-set/native-smoke.cpp',source_sha256=sha(recipe/'libc-working-set/native-smoke.cpp'),archive='libc.a',member=smoke.name,object_sha256=sha(smoke)))
        if a.clock_smoke:
            start='extern "C" uint32_t aluminos_browser_entry_v1_start(uint8_t const* bytes, size_t length, uint32_t width, uint32_t height, uint64_t id)\n{\n    aluminos_browser_v1_assert_owner_thread();'
            text='#include <stdint.h>\nextern "C" uint32_t aluminos_libc_clock_probe();\n'+once(text,start,start+'\n    if (aluminos_libc_clock_probe()) return ALUMINOS_BROWSER_ENTRY_STATE;')
            smoke=objects/'libc-clock-probe.o'
            compile_file(libdb,'/options/internal/generic/allocator.cpp',recipe/'libc-clock-probe/native-clock.cpp',smoke)
            run([tools/'llvm-ar','rD',bundle/'libc.a',smoke])
            changes.append(dict(path='libc-clock-probe/native-clock.cpp',source_sha256=sha(recipe/'libc-clock-probe/native-clock.cpp'),archive='libc.a',member=smoke.name,object_sha256=sha(smoke)))
        if a.memory_latency_smoke:
            start='extern "C" uint32_t aluminos_browser_entry_v1_start(uint8_t const* bytes, size_t length, uint32_t width, uint32_t height, uint64_t id)\n{\n    aluminos_browser_v1_assert_owner_thread();'
            text='#include <stdint.h>\nextern "C" uint32_t aluminos_libc_memory_latency_probe();\n'+once(text,start,start+'\n    if (aluminos_libc_memory_latency_probe()) return ALUMINOS_BROWSER_ENTRY_STATE;')
            smoke=objects/'libc-memory-latency.o'
            compile_file(libdb,'/options/internal/generic/allocator.cpp',recipe/'libc-memory-latency/native-latency.cpp',smoke)
            run([tools/'llvm-ar','rD',bundle/'libc.a',smoke])
            changes.append(dict(path='libc-memory-latency/native-latency.cpp',source_sha256=sha(recipe/'libc-memory-latency/native-latency.cpp'),archive='libc.a',member=smoke.name,object_sha256=sha(smoke)))
        if a.rpmalloc_api_smoke:
            start='extern "C" uint32_t aluminos_browser_entry_v1_start(uint8_t const* bytes, size_t length, uint32_t width, uint32_t height, uint64_t id)\n{\n    aluminos_browser_v1_assert_owner_thread();'
            text='#include <stdint.h>\nextern "C" uint32_t aluminos_rpmalloc_public_smoke();\n'+once(text,start,start+'\n    if (aluminos_rpmalloc_public_smoke()) return ALUMINOS_BROWSER_ENTRY_STATE;')
            src=recipe/'libc-rpmalloc-replacement/public-smoke.cpp';obj=objects/'rpmalloc-public-smoke.o'
            compile_file(libdb,'/options/internal/generic/allocator.cpp',src,obj)
            run([tools/'llvm-ar','rD',bundle/'libc.a',obj])
            changes.append(dict(path='rpmalloc public ABI diagnostic',source_sha256=sha(src),object_sha256=sha(obj)))
        if a.jemalloc_smoke:
            jecombined=build_jemalloc()
            smoke=objects/'jemalloc-native-smoke.o'
            compile_file(libdb,'/options/internal/generic/allocator.cpp',recipe/'libc-jemalloc/native-smoke.cpp',smoke,['-I'+str(work/'entry')])
            run([tools/'llvm-ar','rD',bundle/'libc.a',jecombined,smoke])
            start='extern "C" uint32_t aluminos_browser_entry_v1_start(uint8_t const* bytes, size_t length, uint32_t width, uint32_t height, uint64_t id)\n{\n    aluminos_browser_v1_assert_owner_thread();'
            text='#include <stdint.h>\nextern "C" uint32_t aluminos_libc_jemalloc_smoke();\n'+once(text,start,start+'\n    if (aluminos_libc_jemalloc_smoke()) return ALUMINOS_BROWSER_ENTRY_STATE;')
            changes.append(dict(path='private jemalloc native probe',object_sha256=sha(jecombined),smoke_sha256=sha(smoke)))
            if a.jemalloc_replacement:
                public=objects/'jemalloc-public-smoke.o'
                compile_file(libdb,'/options/internal/generic/allocator.cpp',recipe/'libc-jemalloc/public-smoke.cpp',public,['-I'+str(work/'entry')])
                run([tools/'llvm-ar','rD',bundle/'libc.a',public])
                text='#include <stdint.h>\nextern "C" uint32_t aluminos_jemalloc_public_smoke();\n'+once(text,start,start+'\n    if (aluminos_jemalloc_public_smoke()) return ALUMINOS_BROWSER_ENTRY_STATE;')
                changes.append(dict(path='public jemalloc API probe',object_sha256=sha(public),source_sha256=sha(recipe/'libc-jemalloc/public-smoke.cpp')))

        if a.rpmalloc_smoke:
            start='extern "C" uint32_t aluminos_browser_entry_v1_start(uint8_t const* bytes, size_t length, uint32_t width, uint32_t height, uint64_t id)\n{\n    aluminos_browser_v1_assert_owner_thread();'
            text='#include <stdint.h>\nextern "C" uint32_t aluminos_libc_rpmalloc_smoke();\n'+once(text,start,start+'\n    if (aluminos_libc_rpmalloc_smoke()) return ALUMINOS_BROWSER_ENTRY_STATE;')
            prepared=out/'rpmalloc-source'
            run(['python3',recipe/'libc-rpmalloc/prepare.py',recipe/'libc-rpmalloc/rpmalloc-2.0.1.tar.gz',prepared])
            rp_root=prepared/'rpmalloc-beef233c176b235587c0145f765e4316e5ca60d1/rpmalloc'
            macros=json.loads((recipe/'libc-rpmalloc/bootstrap-defines.json').read_text())
            for name,src,is_c in [('rpmalloc',rp_root/'rpmalloc.c',True),('native',recipe/'libc-rpmalloc/native.c',True),('bootstrap-services',recipe/'libc-rpmalloc/bootstrap-services.cpp',False),('native-smoke',recipe/'libc-rpmalloc/native-smoke.cpp',False)]:
                flags=['-I'+str(rp_root)]
                if is_c:flags+=['-x','c','-std=c11','-DENABLE_OVERRIDE=0','-DENABLE_PRELOAD=0','-DENABLE_STATISTICS=0','-DENABLE_DECOMMIT=0','-DNDEBUG']
                if name=='rpmalloc':flags+=['-D'+k+'='+v for k,v in macros.items()]
                obj=objects/('rpmalloc-'+name+'.o')
                compile_file(libdb,'/options/internal/generic/allocator.cpp',src,obj,trailing=flags,language_c=is_c)
                run([tools/'llvm-ar','rD',bundle/'libc.a',obj])
                changes.append(dict(path='libc-rpmalloc/'+name,archive='libc.a',member=obj.name,source_sha256=sha(src),object_sha256=sha(obj)))
            changes.append(dict(path='libc-rpmalloc private native diagnostic',prepared_hashes_sha256=sha(prepared/'prepared-hashes.json'),public_malloc_override=False))
        if a.mimalloc_smoke:
            start='extern "C" uint32_t aluminos_browser_entry_v1_start(uint8_t const* bytes, size_t length, uint32_t width, uint32_t height, uint64_t id)\n{\n    aluminos_browser_v1_assert_owner_thread();'
            text='#include <stdint.h>\nextern "C" uint32_t aluminos_libc_mimalloc_smoke();\n'+once(text,start,start+'\n    if (aluminos_libc_mimalloc_smoke()) return ALUMINOS_BROWSER_ENTRY_STATE;')
            prepared=out/'mimalloc-source';compiled=objects/'mimalloc'
            run(['python3',recipe/'libc-mimalloc/prepare.py',recipe/'libc-mimalloc/mimalloc-v2.5.2.tar.gz',prepared])
            run(['python3',recipe/'libc-mimalloc/compile-spark.py',root,prepared,compiled])
            for name in ['mimalloc.o','native-smoke.o']:
                obj=compiled/name
                run([tools/'llvm-ar','rD',bundle/'libc.a',obj])
                changes.append(dict(path='libc-mimalloc/'+name,archive='libc.a',member=name,object_sha256=sha(obj)))
            changes.append(dict(path='libc-mimalloc native portability prototype',prepared_hashes_sha256=sha(prepared/'prepared-hashes.json'),compilation=json.loads((compiled/'provenance.json').read_text()),compile_commands=json.loads((compiled/'commands.json').read_text()),public_malloc_override=False))
        if a.string_profile:
            start='extern "C" uint32_t aluminos_browser_entry_v1_start(uint8_t const* bytes, size_t length, uint32_t width, uint32_t height, uint64_t id)\n{\n    aluminos_browser_v1_assert_owner_thread();'
            text='#include "'+str(recipe/'libc-string-profile/native-export.h')+'"\n'+once(text,start,start+'\n    aluminos_libc_string_profile_enable();')
            text=once(text,anchor,'    aluminos_libc_string_profile_sample();\n'+anchor)
            extras.append(recipe/'libc-string-profile/native-export.cpp')
        new=source/'entry.cpp';new.write_text(text)
        entryobjects=[]
        for src in [new,*extras]:
            obj=objects/(src.stem+'.o');compile_file(work/'build/aarch64-browser/compile_commands.json','/AluminOSBrowser/Engine.cpp',src,obj,['-I'+str(work/'entry')]);entryobjects.append(obj)
        (bundle/'libaluminos-browser-entry.a').unlink();run([tools/'llvm-ar','rcsD',bundle/'libaluminos-browser-entry.a',*entryobjects])
        changes.append(dict(path='OS entry adapter',source_sha256=sha(original),transformed_sha256=sha(new),objects={p.name:sha(p) for p in entryobjects}))
    # Verify unchanged genuine engine/dependency bytes, including all LibJS,
    # LibWeb, GC, raster, UI and networking engine archives.
    allowed={'libc.a'} | ({'libaluminos-browser-entry.a'} if a.profile or a.thread_smoke or a.allocation_smoke or a.string_profile or a.large_cache_smoke or a.working_set_smoke or a.clock_smoke or a.memory_latency_smoke or a.mimalloc_smoke or a.rpmalloc_smoke or a.rpmalloc_api_smoke or a.jemalloc_smoke else set())
    for r in descriptor['archives']:
        if r['name'] not in allowed:assert sha(bundle/r['name'])==r['sha256']
    shutil.copyfile(parent/'audit-summary.json',bundle/'parent-audit-summary.json')
    manifest=json.loads((bundle/'archive-manifest.json').read_text());manifest['directory']=str(bundle)
    for r in manifest['archives']:r.update(source=str(bundle/r['name']),sha256=sha(bundle/r['name']))
    manifest['allocator_bridge_sha256']=sha(bundle/'allocator-bridge.o')
    write(bundle/'archive-manifest.json',manifest)
    report=dict(parent_descriptor_sha256=sha(parent/'descriptor.json'),os_only=True,ladybird_archives_unchanged=True,profile=a.profile,string_profile=a.string_profile,thread_smoke=a.thread_smoke,allocation_smoke=a.allocation_smoke,allocation_fastpath=a.allocation_fastpath,large_cache=a.large_cache,large_cache_smoke=a.large_cache_smoke,constant_allocator=a.constant_allocator,mutex_fastpath=a.mutex,optimized_memcmp=a.memcmp,changes=changes,commands=commands,recipe={str(p.relative_to(recipe)):sha(p) for p in recipe.rglob('*') if p.is_file()},accepted=False)
    report['working_set_smoke']=a.working_set_smoke
    report['arm_isa']=arm_isa
    report['clock_smoke']=a.clock_smoke
    report['memory_latency_smoke']=a.memory_latency_smoke
    report['mimalloc_smoke']=a.mimalloc_smoke
    report['rpmalloc_smoke']=a.rpmalloc_smoke
    report['jemalloc_smoke']=a.jemalloc_smoke
    report['jemalloc_replacement']=a.jemalloc_replacement
    report['rpmalloc_replacement']=a.rpmalloc_replacement
    report['rpmalloc_api_smoke']=a.rpmalloc_api_smoke
    report['mimalloc_replacement']=a.mimalloc_replacement
    report['mimalloc_prefetch']=a.mimalloc_prefetch
    report['mimalloc_diagnostics']=a.mimalloc_diagnostics
    report['allocator_lto']=a.allocator_lto
    report['boundary_lto']=a.boundary_lto
    report['boundary_lto_provenance']=boundary_report
    write(bundle/'os-derivative.json',report)
    oldaudit=json.loads((parent/'audit-summary.json').read_text())
    audit=dict(complete=False,accepted=False,normal_ram='1',failures=[],uncovered=oldaudit['uncovered']+[dict(reason='OS derivative changed-object commands recorded separately; inherited audit covers unchanged archives. Runtime acceptance separate.')],provenance=dict(policy=json.loads((bundle/'build-policy.json').read_text()),manifest_sha256=sha(bundle/'archive-manifest.json')),parent_audit_sha256=sha(parent/'audit-summary.json'))
    write(bundle/'audit-summary.json',audit)
    def record(name):return dict(name=name,sha256=sha(bundle/name),bytes=(bundle/name).stat().st_size)
    descriptor.update(id=a.id,packager_sha256=sha(Path(__file__)),os_only=True,diagnostic_profile=a.mimalloc_diagnostics or a.profile or a.string_profile or a.thread_smoke or a.allocation_smoke or a.large_cache_smoke or a.working_set_smoke or a.clock_smoke or a.memory_latency_smoke or a.mimalloc_smoke or a.rpmalloc_smoke or a.rpmalloc_api_smoke or a.jemalloc_smoke)
    descriptor['archives']=[record(r['name']) for r in descriptor['archives']]
    descriptor['bridge']=record('allocator-bridge.o')
    extra_evidence=['parent-audit-summary.json','os-derivative.json']
    if a.mimalloc_replacement or a.rpmalloc_replacement or a.jemalloc_replacement:
        extra_evidence+=['allocator-rebuild-manifest.json','allocator-consumers.json']
    descriptor['evidence']=[record(r['name']) for r in descriptor['evidence']]+[record(name) for name in extra_evidence]
    write(bundle/'descriptor.json',descriptor)
    for p in bundle.iterdir():p.chmod(0o444)
    bundle.chmod(0o555)
    print(a.id+'@'+sha(bundle/'descriptor.json'))

if __name__=='__main__':main()
