#!/usr/bin/env python3
"""Pinned Linux source preparation and native directory-index hash qualification.
Runs on a remote build runner; all generated data remains under target/.
"""
import ctypes as C
import ctypes.util
import hashlib
import json
import os
from pathlib import Path
import random
import subprocess
import tarfile
import time

ROOT = Path(__file__).resolve().parents[2]
VERSION = '7.3.1'
ARCHIVE_SHA = 'fa595aad93734f829c963c2a90ef7c3673224fd7fdae7b49406e397cde2de231'
HASH_SHA = 'c4f3cc94e8c576c90eb91e723f8d96a30bdef7d9816da14aadfcccb47c1cd9ba'

def main():
    work = ROOT / 'target/ext4-port'
    work.mkdir(parents=True, exist_ok=True)
    invocation = ROOT / 'target/xtask/logs' / ('run-' + str(time.time_ns()) + '-' + str(os.getpid()))
    invocation.mkdir(parents=True)
    print('Invocation: ' + str(invocation), flush=True)
    archive = ROOT / 'target/ext4-preflight' / f'linux-{VERSION}.tar.xz'
    if not archive.exists():
        archive = work / f'linux-{VERSION}.tar.xz'
        if not archive.exists():
            temporary = archive.with_suffix('.download')
            subprocess.run(['curl','--fail','--location','--output',str(temporary),
                            f'https://cdn.kernel.org/pub/linux/kernel/v7.x/linux-{VERSION}.tar.xz'],check=True)
            temporary.replace(archive)
    if hashlib.file_digest(archive.open('rb'),'sha256').hexdigest() != ARCHIVE_SHA:
        raise ValueError('Linux archive checksum mismatch')
    source = work / 'source'
    source.mkdir(exist_ok=True)
    digests = {}
    with tarfile.open(archive) as tar:
        prefix = f'linux-{VERSION}/'
        for member in tar:
            if not member.isfile() or not member.name.startswith(prefix): continue
            relative = member.name[len(prefix):]
            if not (relative.startswith(('fs/ext4/','fs/jbd2/','LICENSES/')) or relative in ('COPYING','include/linux/jbd2.h','lib/crc/crc32-main.c')): continue
            if '..' in Path(relative).parts: raise ValueError('unsafe source path')
            data = tar.extractfile(member).read()
            path = source / relative
            path.parent.mkdir(parents=True,exist_ok=True)
            path.write_bytes(data)
            digests[relative] = hashlib.sha256(data).hexdigest()
    if digests['fs/ext4/hash.c'] != HASH_SHA: raise ValueError('hash source mismatch')
    original = (source/'fs/ext4/hash.c').read_text()
    start = original.index('#include <linux/fs.h>')
    end = original.index('#define DELTA')
    adapted = original[:start] + '#include "hash_adapter.h"\n\n' + original[end:]
    # No encryption or Unicode shim that pretends success. Those capabilities
    # must be rejected at mount admission until implemented.
    start = adapted.index('\tcase DX_HASH_SIPHASH:')
    end = adapted.index('\tdefault:',start)
    adapted = adapted[:start] + '\tcase DX_HASH_SIPHASH:\n\t\treturn -EOPNOTSUPP;\n' + adapted[end:]
    start = adapted.index('\t\text4_warning(dir->i_sb,')
    end = adapted.index('\n\t\treturn -EINVAL;',start)
    adapted = adapted[:start] + adapted[end:]
    generated = work/'hash.c'
    generated.write_text(adapted)
    include = ROOT/'toolchains/ext4'
    lib = work/'hash.so'
    common = ['-std=c11','-O2','-Wall','-Wextra','-Werror','-Wno-unused-parameter','-I'+str(include)]
    subprocess.run(['cc',*common,'-shared','-fPIC',str(generated),str(include/'hash_entry.c'),'-o',str(lib)],check=True)
    # Compile the same source without host headers/runtime for both kernel ISAs.
    for target in ('aarch64-none-elf','x86_64-none-elf'):
        for file in (generated,include/'hash_entry.c'):
            subprocess.run(['clang','--target='+target,'-ffreestanding',*common,'-c',str(file),'-o',str(work/(target+'-'+file.stem+'.o'))],check=True)
    native = C.CDLL(str(lib)).aluminos_ext4_dirhash
    native.argtypes = [C.c_char_p,C.c_size_t,C.c_uint,C.POINTER(C.c_uint32),C.POINTER(C.c_uint32)]
    oracle = C.CDLL(ctypes.util.find_library('ext2fs')).ext2fs_dirhash
    oracle.argtypes = [C.c_int,C.c_char_p,C.c_int,C.POINTER(C.c_uint32),C.POINTER(C.c_uint32),C.POINTER(C.c_uint32)]
    oracle.restype = C.c_long
    rng = random.Random(0xE4)
    names = [b'',b'.',b'..',b'hello',bytes(range(1,256))]
    names += [bytes(rng.randrange(1,256) for _ in range(length)) for length in range(1,256)]
    cases = 0
    for version in range(6):
        for words in ([0]*4,[0x12345678,0x89abcdef,0xffffffff,1]):
            seed = (C.c_uint32*4)(*words)
            for name in names:
                output = (C.c_uint32*2)()
                major, minor = C.c_uint32(), C.c_uint32()
                assert native(name,len(name),version,seed,output) == 0
                assert oracle(version,name,len(name),seed,C.byref(major),C.byref(minor)) == 0
                assert list(output) == [major.value,minor.value], (version,name,list(output),major.value,minor.value)
                cases += 1
    for name,length,version in [(None,1,0),(b'x',256,0),(b'x',1,6),(b'x',1,255)]:
        output = (C.c_uint32*2)(123,456)
        assert native(name,length,version,None,output) != 0
        assert list(output)==[123,456]
    from check_metadata import check
    metadata = check(ROOT, work, source, invocation)
    from prepared import record, verify
    record(ROOT,digests)
    verify(ROOT)
    subprocess.run(['python3','toolchains/ext4/test_prepared.py'],cwd=ROOT,check=True)
    test_environment = dict(os.environ, ALUMINOS_EXT4_ORPHAN_IMAGE=metadata['orphan_fixture'], ALUMINOS_EXT4_TEST_IMAGE=metadata['fixture'], ALUMINOS_EXT4_LAYOUT_IMAGE=metadata['layout_fixture'], ALUMINOS_EXT4_RECOVERY_IMAGE=metadata['recovery_fixture'], ALUMINOS_EXT4_RECOVERY_JOURNAL=metadata['recovery_journal'])
    subprocess.run(['python3', str(ROOT/'toolchains/ext4/test_filesystem_program.py'), str(invocation/'c-workload-reference')],cwd=ROOT,check=True)
    subprocess.run(['cargo','test','-p','aluminos-ext4'],cwd=ROOT,env=test_environment,check=True)
    for target in ('aarch64-unknown-none','x86_64-unknown-none'):
        subprocess.run(['cargo','check','-p','aluminos-ext4','--target',target],cwd=ROOT,check=True)
    report = dict(metadata=metadata,linux=VERSION,archive_sha256=ARCHIVE_SHA,files=digests,hash_cases=cases,
                  passed=True,scope='Linux ext4 directory hashes, metadata and clean JBD2 header checks; no filesystem mount or recovery acceptance')
    (invocation/'ext4-hash.json').write_text(json.dumps(report,indent=2)+'\n')
    print(json.dumps({k:v for k,v in report.items() if k!='files'}),flush=True)

if __name__=='__main__': main()
