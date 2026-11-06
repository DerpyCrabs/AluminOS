# SPDX-License-Identifier: GPL-2.0-only
"""Seed the explicit disposable VM fixture with one committed JBD2 transaction."""
import ctypes as C
import ctypes.util
import json
import os
import struct
import subprocess
import sys
from pathlib import Path

def seed(image,primary=False):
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
    uuid=bytes(journal_super[48:64]);seed=crc(0xffffffff,uuid,16)
    features=17;sequence=7
    def signed(block,offset=4092):
        struct.pack_into('>I',block,offset,0);struct.pack_into('>I',block,offset,crc(seed,bytes(block),4096));return bytes(block)
    def commit(seq,seconds=None,nanoseconds=0):
        b=bytearray(4096);struct.pack_into('>III',b,0,0xc03b3998,2,seq);struct.pack_into('>QI',b,48,100+seq if seconds is None else seconds,nanoseconds);return signed(b,16)
    def tx(seq,entries,seconds=None,nanoseconds=0):
        b=bytearray(4096);struct.pack_into('>III',b,0,0xc03b3998,1,seq)
        position=12
        for index,(destination,payload) in enumerate(entries):
            csum=crc(crc(seed,struct.pack('>I',seq),4),payload,4096)
            flags=(2 if index else 0)|(8 if index==len(entries)-1 else 0)
            struct.pack_into('>IIII',b,position,destination,flags,0,csum);position+=16
            if index==0:b[position:position+16]=uuid;position+=16
        return [signed(b),*(payload for _,payload in entries),commit(seq,seconds,nanoseconds)]
    struct.pack_into('<I',sb,96,struct.unpack_from('<I',sb,96)[0]|4)
    struct.pack_into('<I',sb,1020,crc(0xffffffff,bytes(sb[:1020]),1020))
    recovered=bytearray(sb)
    entries=[(target,b'R'*4096)]
    if primary:
        struct.pack_into('<I',recovered,48,123456)
        struct.pack_into('<I',recovered,1020,crc(0xffffffff,bytes(recovered[:1020]),1020))
        with image.open('rb') as disk:payload=bytearray(disk.read(4096))
        payload[1024:2048]=recovered
        entries.insert(0,(0,bytes(payload)))

    journal=bytearray(len(mapping)*4096)
    header=bytearray(journal_super)
    struct.pack_into('>II',header,24,sequence,1)
    struct.pack_into('>III',header,36,0,features,0);header[80]=4
    struct.pack_into('>I',header,252,0)
    struct.pack_into('>I',header,252,crc(0xffffffff,bytes(header[:1024]),1024))
    journal[:4096]=header
    for i,record in enumerate(tx(7,entries),1):
        journal[i*4096:(i+1)*4096]=record
    struct.pack_into('<I',sb,96,struct.unpack_from('<I',sb,96)[0]|4)
    struct.pack_into('<I',sb,1020,crc(0xffffffff,bytes(sb[:1020]),1020))
    with image.open('r+b') as disk:
        for logical,physical in enumerate(mapping):
            disk.seek(physical*4096);disk.write(journal[logical*4096:(logical+1)*4096])
        disk.seek(1024);disk.write(sb);disk.flush();os.fsync(disk.fileno())
    clean=bytearray(recovered)
    struct.pack_into('<I',clean,96,struct.unpack_from('<I',clean,96)[0]&~4)
    struct.pack_into('<H',clean,58,1)
    struct.pack_into('<I',clean,1020,crc(0xffffffff,bytes(clean[:1020]),1020))
    empty=bytearray(header)
    # One committed transaction: descriptor + payloads + commit.
    # Linux resumes at end_transaction+1 and after the commit block.
    struct.pack_into('>II',empty,24,9,0);struct.pack_into('>I',empty,88,3+len(entries))
    struct.pack_into('>I',empty,252,0);struct.pack_into('>I',empty,252,crc(0xffffffff,bytes(empty[:1024]),1024))
    overwrite=[]
    if primary:
        # Independent oracle for the guest's inode-owned partial overwrite.
        # e2fsprogs supplies the inode location and CRC32C, never the port.
        query=subprocess.run(['debugfs','-R','imap /extent-probe',str(image)],capture_output=True,text=True,check=True)
        location=query.stdout.split('located at block ')[1]
        inode_block=int(location.split(',')[0]);inode_offset=int(location.split('offset ')[1].strip(),16)
        with image.open('rb') as disk:
            disk.seek(inode_block*4096);inode_page=bytearray(disk.read(4096))
        raw=bytearray(inode_page[inode_offset:inode_offset+256])
        seconds=123456789;nanoseconds=987654321
        struct.pack_into('<II',raw,12,seconds,seconds)
        struct.pack_into('<II',raw,132,nanoseconds<<2,nanoseconds<<2)
        raw[124:126]=b'\0'*2;raw[130:132]=b'\0'*2
        inode_seed=crc(crc(crc(0xffffffff,bytes(sb[104:120]),16),struct.pack('<I',12),4),bytes(raw[100:104]),4)
        inode_crc=crc(inode_seed,bytes(raw),256)
        struct.pack_into('<H',raw,124,inode_crc&0xffff);struct.pack_into('<H',raw,130,inode_crc>>16)
        inode_page[inode_offset:inode_offset+256]=raw
        payload=bytearray(b'R'*4096);payload[113:2824]=b'X'*2711
        records=tx(10,[(target,bytes(payload)),(inode_block,bytes(inode_page))],seconds,nanoseconds)
        final_header=bytearray(empty)
        struct.pack_into('>II',final_header,24,12,0);struct.pack_into('>I',final_header,88,5)
        struct.pack_into('>I',final_header,252,0);struct.pack_into('>I',final_header,252,crc(0xffffffff,bytes(final_header[:1024]),1024))
        overwrite=[(target*4096,list(payload)),(inode_block*4096,list(inode_page)),(mapping[0]*4096,list(final_header))]
        overwrite.extend((mapping[i]*4096,list(record)) for i,record in enumerate(records,1))
        from append_oracle import expected
        overwrite.extend(expected(image,clean,inode_page,inode_block,inode_offset,inode_seed,mapping,final_header,tx,crc))
        from lifecycle_oracle import expected as lifecycle
        overwrite.extend(lifecycle(image,overwrite,mapping,tx,crc))
    return dict(target=target*4096,journal=mapping[0]*4096,empty=list(empty),clean=list(clean),overwrite=overwrite)

if __name__=='__main__':
    # Only the runner's newly created, owned test image is accepted.
    image=Path(sys.argv[1])
    assert image.name=='block-test.raw' and image.is_file() and not image.is_symlink()
    assert image.stat().st_size==128*1024*1024
    print(json.dumps(seed(image,primary='--primary' in sys.argv[2:])))
