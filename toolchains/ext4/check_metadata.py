# SPDX-License-Identifier: GPL-2.0-only
"""Build actual Linux disk structures/checksum code and test real mkfs metadata."""
import ctypes as C
import ctypes.util
import json
from pathlib import Path
import struct
import subprocess


def check(root, work, source, invocation):
    header = (source/'fs/ext4/ext4.h').read_text()
    begin = header.index('struct ext4_super_block {')
    end = header.index('\n};',begin)+3
    copyright = header[:header.index('#ifndef')]
    (work/'disk_structs.h').write_text(copyright+header[begin:end]+'\n')
    sup = (source/'fs/ext4/super.c').read_text()
    begin = sup.index('__le32 ext4_superblock_csum(')
    end = sup.index('\n}\n',begin)+3
    crc = (source/'lib/crc/crc32-main.c').read_text()
    tables = [[0]*256 for _ in range(8)]
    for byte in range(256):
        value = byte
        for _ in range(8): value = (value>>1) ^ (0x82f63b78 if value&1 else 0)
        tables[0][byte] = value
    for k in range(1, 8):
        for byte in range(256):
            prev = tables[k-1][byte]
            tables[k][byte] = (prev >> 8) ^ tables[0][prev & 0xff]
    text = crc[:crc.index('#include')]
    text += '#include "disk_adapter.h"\n#include "disk_structs.h"\n#define __maybe_unused\n'
    text += 'static const u32 crc32c_sb8[8][256] = {\n'
    for k in range(8):
        text += '  {' + ','.join(hex(x) for x in tables[k]) + '},\n'
    text += '};\n'
    text += (
        '\n#if defined(__x86_64__)\n'
        'static int crc32c_hw_state = 0;\n'
        'static int crc32c_has_sse42(void) {\n'
        '    int st = __atomic_load_n(&crc32c_hw_state, __ATOMIC_RELAXED);\n'
        '    if (st != 0) return st > 0;\n'
        '    u32 eax, ebx, ecx, edx;\n'
        '    __asm__ __volatile__("cpuid"\n'
        '        : "=a"(eax), "=b"(ebx), "=c"(ecx), "=d"(edx)\n'
        '        : "a"(1u), "c"(0u));\n'
        '    (void)eax; (void)ebx; (void)edx;\n'
        '    int has = (ecx & (1u << 20)) ? 1 : -1;\n'
        '    __atomic_store_n(&crc32c_hw_state, has, __ATOMIC_RELAXED);\n'
        '    return has > 0;\n'
        '}\n'
        '#endif\n'
        'u32 ext4_chksum(u32 crc, const void *p, size_t n) {\n'
        '    const unsigned char *s = (const unsigned char *)p;\n'
        '#if defined(__x86_64__)\n'
        '    if (crc32c_has_sse42()) {\n'
        '        uint64_t acc = crc;\n'
        '        while (n >= 8) {\n'
        '            uint64_t v;\n'
        '            __builtin_memcpy(&v, s, 8);\n'
        '            __asm__("crc32q %1, %0" : "+r"(acc) : "r"(v));\n'
        '            s += 8;\n'
        '            n -= 8;\n'
        '        }\n'
        '        u32 acc32 = (u32)acc;\n'
        '        if (n >= 4) {\n'
        '            u32 v;\n'
        '            __builtin_memcpy(&v, s, 4);\n'
        '            __asm__("crc32l %1, %0" : "+r"(acc32) : "r"(v));\n'
        '            s += 4;\n'
        '            n -= 4;\n'
        '        }\n'
        '        while (n--) {\n'
        '            unsigned char b = *s++;\n'
        '            __asm__("crc32b %1, %0" : "+r"(acc32) : "r"(b));\n'
        '        }\n'
        '        return acc32;\n'
        '    }\n'
        '#endif\n'
        '    while (n >= 8) {\n'
        '        u32 lo, hi;\n'
        '        __builtin_memcpy(&lo, s, 4);\n'
        '        __builtin_memcpy(&hi, s + 4, 4);\n'
        '        lo ^= crc;\n'
        '        crc = crc32c_sb8[7][lo & 0xff]\n'
        '            ^ crc32c_sb8[6][(lo >> 8) & 0xff]\n'
        '            ^ crc32c_sb8[5][(lo >> 16) & 0xff]\n'
        '            ^ crc32c_sb8[4][(lo >> 24) & 0xff]\n'
        '            ^ crc32c_sb8[3][hi & 0xff]\n'
        '            ^ crc32c_sb8[2][(hi >> 8) & 0xff]\n'
        '            ^ crc32c_sb8[1][(hi >> 16) & 0xff]\n'
        '            ^ crc32c_sb8[0][(hi >> 24) & 0xff];\n'
        '        s += 8;\n'
        '        n -= 8;\n'
        '    }\n'
        '    while (n--) {\n'
        '        crc = crc32c_sb8[0][(crc ^ *s++) & 0xff] ^ (crc >> 8);\n'
        '    }\n'
        '    return crc;\n'
        '}\n'
    )
    text += sup[:sup.index('#include')] + sup[begin:end]
    unit = work/'metadata.c'
    unit.write_text(text)
    from prepare_inode import prepare
    prepare(source,work)
    from prepare_extents import prepare as prepare_extents
    prepare_extents(source,work)
    from prepare_journal import prepare as prepare_journal
    prepare_journal(source,work)
    from prepare_directory import prepare as prepare_directory
    prepare_directory(source,work)
    include = root/'toolchains/ext4'
    common = ['-std=c11','-O2','-Wall','-Wextra','-Werror','-I'+str(include),'-I'+str(work)]
    lib = work/'metadata.so'
    subprocess.run(['cc',*common,'-shared','-fPIC',str(unit),str(include/'metadata_entry.c'),str(include/'inode_entry.c'),str(include/'extent_entry.c'),str(include/'journal_entry.c'),str(include/'directory_entry.c'),str(include/'recovery_entry.c'),str(include/'scan_entry.c'),str(include/'writer_entry.c'),'-o',str(lib)],check=True)
    for target in ('aarch64-none-elf','x86_64-none-elf'):
        for file in (unit,include/'metadata_entry.c',include/'inode_entry.c',include/'extent_entry.c',include/'journal_entry.c',include/'directory_entry.c',include/'recovery_entry.c',include/'scan_entry.c',include/'writer_entry.c'):
            subprocess.run(['clang','--target='+target,'-ffreestanding',*common,'-c',str(file),'-o',str(work/(target+'-'+file.stem+'.o'))],check=True)
    image = invocation/'fixture.raw'
    with image.open('xb') as f: f.truncate(128*1024*1024)
    flags='none,has_journal,extent,64bit,metadata_csum,dir_index,filetype,flex_bg,sparse_super,large_file,huge_file,extra_isize'
    with (invocation/'mkfs.log').open('w') as log:
        subprocess.run(['mke2fs','-t','ext4','-F','-b4096','-I256','-O',flags,'-E','lazy_itable_init=0,lazy_journal_init=0',str(image)],stdout=log,stderr=subprocess.STDOUT,check=True)
    with image.open('rb') as f: f.seek(1024); original=f.read(1024)
    native=C.CDLL(str(lib)).aluminos_ext4_probe
    native.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.POINTER(C.c_uint64)]
    oracle=C.CDLL(ctypes.util.find_library('ext2fs')).ext2fs_crc32c_le
    oracle.argtypes=[C.c_uint32,C.c_void_p,C.c_size_t]; oracle.restype=C.c_uint32
    assert oracle(0xffffffff,original,1020)==struct.unpack_from('<I',original,1020)[0]
    from check_bitmap import check as check_bitmap
    bitmap_cases=check_bitmap(lib,image,oracle)
    from check_inode_release import check as check_inode_release
    inode_release_cases=check_inode_release(lib,image,oracle)
    from check_inode_claim import check as check_inode_claim
    inode_claim_cases=check_inode_claim(lib,image,oracle)
    from check_inode_new import check as check_inode_new
    inode_new_cases=check_inode_new(lib,image,oracle)
    from check_inode_stat import check as check_inode_stat
    inode_stat_cases=check_inode_stat(lib,image,oracle)
    from check_chmod import check as check_chmod
    chmod_cases=check_chmod(lib,image,oracle)
    cases=0
    def test(data,accepted=False,size=128*1024*1024):
        nonlocal cases
        output=C.c_uint64(0xdeadbeef)
        result=native(bytes(data),len(data),size,C.byref(output))
        assert (result==0)==accepted,(result,len(data))
        assert output.value==(32768 if accepted else 0xdeadbeef)
        cases+=1
    test(original,True)
    group=C.CDLL(str(lib)).aluminos_ext4_group
    group.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t,C.POINTER(C.c_uint64)]
    inode=C.CDLL(str(lib)).aluminos_ext4_inode
    inode.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t]
    with image.open('rb') as f:
        f.seek(4096); descriptor=f.read(64)
        table=C.c_uint64()
        assert group(original,1024,128*1024*1024,0,descriptor,64,C.byref(table))==0
        f.seek(table.value*4096+256); root_inode=f.read(256)
    assert inode(original,1024,128*1024*1024,2,root_inode,256)==0
    assert inode(original,1024,128*1024*1024,3,root_inode,256)!=0
    for offset in range(64):
        bad=bytearray(descriptor); bad[offset]^=1; output=C.c_uint64(123)
        assert group(original,1024,128*1024*1024,0,bytes(bad),64,C.byref(output))!=0
        assert output.value==123
        cases+=1
    for offset in range(256):
        bad=bytearray(root_inode); bad[offset]^=1
        assert inode(original,1024,128*1024*1024,2,bytes(bad),256)!=0
        cases+=1
    from check_extents import check as check_extents
    extent_cases=check_extents(lib,original,root_inode,oracle,image)
    from check_insert import check as check_insert
    insert_cases=check_insert(lib,oracle)
    from check_trim import check as check_trim
    trim_cases=check_trim(lib,oracle)
    from check_growth import check as check_growth
    growth_cases=check_growth(lib,image,oracle)
    from check_shrink import check as check_shrink
    shrink_cases=check_shrink(lib,image,oracle)
    from check_journal import check as check_journal
    journal_cases=check_journal(lib,image,oracle)
    # Valid checksum with a malicious out-of-volume inode-table address.
    bad=bytearray(descriptor); struct.pack_into('<I',bad,8,0xffffffff)
    struct.pack_into('<H',bad,30,0)
    seed=oracle(0xffffffff,original[104:120],16)
    seed=oracle(seed,bytes(4),4)
    struct.pack_into('<H',bad,30,oracle(seed,bytes(bad),64)&65535)
    output=C.c_uint64(123)
    assert group(original,1024,128*1024*1024,0,bytes(bad),64,C.byref(output))!=0
    assert output.value==123

    for offset in range(1024):
        altered=bytearray(original); altered[offset]^=1
        test(altered)
    for offset,fmt,value in [(96,'I',0x800002c2),(100,'I',0x8000044b),
                             (96,'I',0x2c6),(24,'I',31),(32,'I',0),
                             (40,'I',0),(88,'H',128),(254,'H',32),
                             (232,'I',12),(58,'H',0),(4,'I',0xffffffff)]:
        altered=bytearray(original); struct.pack_into('<'+fmt,altered,offset,value)
        struct.pack_into('<I',altered,1020,oracle(0xffffffff,bytes(altered),1020))
        test(altered)
    test(original,size=4096)
    test(original[:1023])
    with (invocation/'nested-write.log').open('w') as log:
        subprocess.run(['debugfs','-w','-R',f'write {invocation/"extent-input.bin"} /lost+found/nested',str(image)],stdout=log,stderr=subprocess.STDOUT,check=True)
    full=invocation/'root-full.bin'
    full.write_bytes(b''.join(bytes([65+i])*4096 if i%2==0 else bytes(4096) for i in range(8)))
    with (invocation/'root-full-write.log').open('w') as log:
        subprocess.run(['debugfs','-w','-R',f'write {full} /root-full',str(image)],stdout=log,stderr=subprocess.STDOUT,check=True)
    leaf_full=invocation/'leaf-full.bin'
    leaf_full.write_bytes(b''.join(bytes([65+i%26])*4096 if i%2==0 else bytes(4096) for i in range(680)))
    with (invocation/'leaf-full-write.log').open('w') as log:
        subprocess.run(['debugfs','-w','-R',f'write {leaf_full} /leaf-full',str(image)],stdout=log,stderr=subprocess.STDOUT,check=True)
    index_full=invocation/'index-full.bin'
    index_full.write_bytes(b''.join(bytes([65+i%26])*4096 if i%2==0 else bytes(4096) for i in range(2712)))
    with (invocation/'index-full-write.log').open('w') as log:
        subprocess.run(['debugfs','-w','-R',f'write {index_full} /index-full',str(image)],stdout=log,stderr=subprocess.STDOUT,check=True)
    with (invocation/'fsck.log').open('w') as log:
        subprocess.run(['e2fsck','-fn',str(image)],stdout=log,stderr=subprocess.STDOUT,check=True)
    from check_orphan import check as check_orphan
    orphan_cases,orphan_fixture=check_orphan(lib,image,oracle)
    retained_orphans=work/('orphans-'+invocation.name+'.raw');orphan_fixture.rename(retained_orphans);orphan_fixture=retained_orphans
    # Disk is a disposable host-tools fixture, not a trace needed for acceptance.
    # Keep it remotely but exclude from runner evidence copy.
    retained=work/('fixture-'+invocation.name+'.raw'); image.rename(retained)
    layout_image=work/('layout-'+invocation.name+'.raw')
    with layout_image.open('xb') as f: f.truncate(1024*1024*1024)
    with (invocation/'layout-mkfs.log').open('w') as log:
        subprocess.run(['mke2fs','-t','ext4','-F','-b4096','-I256','-O',flags,'-E','lazy_itable_init=0,lazy_journal_init=0',str(layout_image)],stdout=log,stderr=subprocess.STDOUT,check=True)
    from check_directory import check as check_directory
    directory_cases=check_directory(lib,retained)
    from check_recovery import check as check_recovery
    recovery_cases=check_recovery(lib)
    from check_scan import check as check_scan
    scan_cases=check_scan(lib)
    from check_replay import check as check_replay
    replay_cases=check_replay(lib)
    from check_writer import check as check_writer
    writer_cases=check_writer(lib)
    from check_interop import check as check_interop
    interop_cases=check_interop(lib,retained,work,invocation)
    recovery_fixture=work/('interop-'+invocation.name)/'committed-dirty.raw'
    recovery_journal=recovery_fixture.with_name('committed-journal.bin')
    report=dict(chmod_cases=chmod_cases,inode_stat_cases=inode_stat_cases,inode_new_cases=inode_new_cases,inode_claim_cases=inode_claim_cases,orphan_fixture=str(orphan_fixture),orphan_cases=orphan_cases,shrink_cases=shrink_cases,trim_cases=trim_cases,inode_release_cases=inode_release_cases,growth_cases=growth_cases,insert_cases=insert_cases,bitmap_cases=bitmap_cases,writer_cases=writer_cases,recovery_fixture=str(recovery_fixture),recovery_journal=str(recovery_journal),interop_cases=interop_cases,replay_cases=replay_cases,scan_cases=scan_cases,recovery_cases=recovery_cases,directory_cases=directory_cases,layout_fixture=str(layout_image),passed=True,cases=cases,extent_cases=extent_cases,journal_cases=journal_cases,fixture=str(retained),scope='ext4 metadata and clean JBD2 header admission; not mount or journal replay')
    (invocation/'ext4-metadata.json').write_text(json.dumps(report,indent=2)+'\n')
    return report
