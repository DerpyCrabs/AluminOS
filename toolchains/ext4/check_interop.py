# SPDX-License-Identifier: GPL-2.0-only
"""Differential replay against e2fsck on disposable copies, never real disks."""
import ctypes as C
import ctypes.util
import hashlib
import json
import struct
import subprocess

def check(lib,image,work,invocation):
    crc=C.CDLL(ctypes.util.find_library('ext2fs')).ext2fs_crc32c_le
    crc.argtypes=[C.c_uint32,C.c_void_p,C.c_size_t];crc.restype=C.c_uint32
    with image.open('rb') as disk:
        disk.seek(1024);sb=bytearray(disk.read(1024))
        number=struct.unpack_from('<I',sb,224)[0];per_group=struct.unpack_from('<I',sb,40)[0]
        disk.seek(4096+(number-1)//per_group*64);gd=disk.read(64)
        table=struct.unpack_from('<I',gd,8)[0]|(struct.unpack_from('<I',gd,40)[0]<<32)
        disk.seek(table*4096+(number-1)%per_group*256);inode=disk.read(256)
        assert struct.unpack_from('<H',inode,46)[0]==0
        size=struct.unpack_from('<I',inode,4)[0]|(struct.unpack_from('<I',inode,108)[0]<<32)
        mapping=[None]*(size//4096)
        for index in range(struct.unpack_from('<H',inode,42)[0]):
            logical,length,high,low=struct.unpack_from('<IHHI',inode,52+index*12)
            assert 0<length<=32768
            for i in range(length):mapping[logical+i]=(high<<32)+low+i
        assert all(block is not None for block in mapping)
        disk.seek(mapping[0]*4096);journal_super=bytearray(disk.read(4096))
    query=subprocess.run(['debugfs','-R','bmap /extent-probe 0',str(image)],capture_output=True,check=True)
    target=int(query.stdout.strip());assert target not in mapping
    with image.open('rb') as disk:disk.seek(target*4096);before=disk.read(4096)
    uuid=bytes(journal_super[48:64]);seed=crc(0xffffffff,uuid,16)
    features=17;sequence=7
    def signed(block,offset=4092):
        struct.pack_into('>I',block,offset,0);struct.pack_into('>I',block,offset,crc(seed,bytes(block),4096));return bytes(block)
    def commit(seq):
        b=bytearray(4096);struct.pack_into('>III',b,0,0xc03b3998,2,seq);struct.pack_into('>Q',b,48,100+seq);return signed(b,16)
    class Input(C.Structure):_fields_=[('block',C.c_uint64),('data',C.c_ubyte*4096)]
    encode=C.CDLL(str(lib)).aluminos_jbd2_encode
    encode.argtypes=[C.c_uint32,C.c_uint32,C.c_void_p,C.c_uint64,C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t]
    def tx(seq,payload):
        source=Input();source.block=target;source.data[:]=payload
        output=C.create_string_buffer(3*4096)
        assert encode(features,seq,uuid,image.stat().st_size//4096,C.byref(source),1,100+seq,0,output,len(output))==0
        data=bytes(output)
        return [data[n:n+4096] for n in range(0,len(data),4096)]
    def revoke(seq):
        b=bytearray(4096);struct.pack_into('>IIIII',b,0,0xc03b3998,5,seq,20,target);return signed(b)
    a=b'R'*4096;b=b'S'*4096
    cases=[('committed',tx(7,a),a,1),('uncommitted',tx(7,a)[:-1],before,1),
           ('revoked',tx(7,a)+[revoke(8),commit(8)],before,1),
           ('reused',tx(7,a)+[revoke(8),commit(8)]+tx(9,b),b,1),
           ('wrapped',tx(7,a),a,len(mapping)-2)]
    class Slot(C.Structure):_fields_=[('block',C.c_uint64),('sequence',C.c_uint32),('reserved',C.c_uint32)]
    class Block(C.Structure):_fields_=[('block',C.c_uint64),('data',C.c_ubyte*4096)]
    recovery_admit=C.CDLL(str(lib)).aluminos_ext4_journal_recovery
    recovery_admit.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_void_p,C.c_size_t,C.c_uint32,C.POINTER(C.c_uint64)]
    clean_probe=C.CDLL(str(lib)).aluminos_ext4_probe
    clean_probe.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.POINTER(C.c_uint64)]
    fn=C.CDLL(str(lib)).aluminos_jbd2_replay
    fn.argtypes=[C.c_void_p,C.c_size_t,C.POINTER(C.c_uint64),C.c_void_p,C.c_uint64,C.c_void_p,C.c_size_t,C.c_void_p,C.c_size_t,C.POINTER(C.c_size_t)]
    retained=work/('interop-'+invocation.name);retained.mkdir()
    results=[]
    for name,records,expected,start in cases:
        journal=bytearray(len(mapping)*4096)
        header=bytearray(journal_super)
        struct.pack_into('>II',header,24,sequence,start)
        struct.pack_into('>III',header,36,0,features,0);header[80]=4
        struct.pack_into('>I',header,252,0);struct.pack_into('>I',header,252,crc(0xffffffff,bytes(header[:1024]),1024))
        journal[:4096]=header
        position=start
        for record in records:
            journal[position*4096:(position+1)*4096]=record;position+=1
            if position==len(mapping):position=1
        marked=bytearray(sb);struct.pack_into('<I',marked,96,struct.unpack_from('<I',marked,96)[0]|4)
        struct.pack_into('<I',marked,1020,crc(0xffffffff,bytes(marked[:1020]),1020))
        admitted=(C.c_uint64*7)()
        assert recovery_admit(bytes(marked),1024,image.stat().st_size,bytes(header),4096,len(mapping),admitted)==0
        assert list(admitted)==[image.stat().st_size//4096,len(mapping),1,start,sequence,features,seed]
        untouched=C.c_uint64(777)
        assert clean_probe(bytes(marked),1024,image.stat().st_size,C.byref(untouched))!=0 and untouched.value==777
        config=(C.c_uint64*5)(*admitted[2:]);slots=(Slot*32)();output=(Block*8)();count=C.c_size_t(999)
        result=fn(bytes(journal),len(journal),config,uuid,image.stat().st_size//4096,slots,32,output,8,C.byref(count))
        assert result==0,(name,result)
        recovered={entry.block:bytes(entry.data) for entry in output[:count.value]}
        assert set(recovered)<={target}
        assert recovered.get(target,before)==expected,name
        # Preserve the exact dirty image as evidence; e2fsck changes only its clone.
        dirty=retained/(name+'-dirty.raw');oracle=retained/(name+'-oracle.raw')
        (retained/(name+'-journal.bin')).write_bytes(journal)
        subprocess.run(['cp','--reflink=auto','--sparse=always',str(image),str(dirty)],check=True)
        with dirty.open('r+b') as disk:
            for logical,physical in enumerate(mapping):disk.seek(physical*4096);disk.write(journal[logical*4096:(logical+1)*4096])
            disk.seek(1024);disk.write(marked)
        subprocess.run(['cp','--reflink=auto','--sparse=always',str(dirty),str(oracle)],check=True)
        recovery=subprocess.run(['e2fsck','-fy','-E','journal_only',str(oracle)],capture_output=True)
        (invocation/(name+'-recovery.log')).write_bytes(recovery.stdout+recovery.stderr)
        assert recovery.returncode in (0,1),(name,recovery.returncode,recovery.stdout,recovery.stderr)
        with oracle.open('rb') as disk:
            disk.seek(target*4096);actual=disk.read(4096)
            disk.seek(1024);clean=disk.read(1024)
        assert actual==expected,(name,'oracle content mismatch')
        assert struct.unpack_from('<I',clean,96)[0]&4==0,(name,'needs_recovery not cleared')
        # Also check every byte of the file, not only the replay target block.
        dump=subprocess.run(['debugfs','-R','cat /extent-probe',str(oracle)],capture_output=True,check=True)
        wanted=b''.join(bytes([65+i])*4096 if i%2==0 else bytes(4096) for i in range(17))
        assert dump.stdout==expected+wanted[4096:],(name,'whole-file mismatch')
        fsck=subprocess.run(['e2fsck','-fn',str(oracle)],capture_output=True)
        (invocation/(name+'-post-fsck.log')).write_bytes(fsck.stdout+fsck.stderr)
        assert fsck.returncode==0,(name,'post-recovery fsck',fsck.stdout,fsck.stderr)
        results.append(dict(case=name,dirty_image=str(dirty),oracle_image=str(oracle),replayed_blocks=count.value,
                            file_sha256=hashlib.sha256(dump.stdout).hexdigest(),e2fsck_exit=recovery.returncode,post_fsck_exit=fsck.returncode))
    (invocation/'recovery-interop.json').write_text(json.dumps(dict(passed=True,cases=results,scope='native Linux-derived transaction encoder on ext4 images; native replay in memory compared with e2fsck disk recovery; no native durable writes'),indent=2)+'\n')
    return len(results)
