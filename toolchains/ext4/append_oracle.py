# SPDX-License-Identifier: GPL-2.0-only
"""Independent expected bytes for the disposable VM's one-block append.
No native-port code is called. This fixture has one group and one extent leaf.
"""
import struct

def expected(image,clean,inode_page,inode_block,inode_offset,inode_seed,mapping,header,tx,crc):
    with image.open('rb') as disk:
        primary=bytearray(disk.read(4096));disk.seek(4096);descriptors=bytearray(disk.read(4096))
        bitmap_block=struct.unpack_from('<I',descriptors,0)[0]|(struct.unpack_from('<I',descriptors,32)[0]<<32)
        disk.seek(bitmap_block*4096);bitmap=bytearray(disk.read(4096))
        raw=bytearray(inode_page[inode_offset:inode_offset+256]);root=raw[40:100]
        assert struct.unpack_from('<HH',root,2)==(1,4) and struct.unpack_from('<H',root,6)[0]==1
        leaf_block=struct.unpack_from('<I',root,16)[0]|(struct.unpack_from('<H',root,20)[0]<<32)
        disk.seek(leaf_block*4096);leaf=bytearray(disk.read(4096))
    block=next(i for i in range(32768) if not(bitmap[i//8]>>(i%8)&1))
    assert block not in mapping and block not in (0,1,bitmap_block,inode_block,leaf_block)
    bitmap[block//8]|=1<<(block%8)
    clean=bytearray(clean);seed=crc(0xffffffff,bytes(clean[104:120]),16)
    gd=bytearray(descriptors[:64]);free=struct.unpack_from('<H',gd,12)[0]|(struct.unpack_from('<H',gd,44)[0]<<16)
    struct.pack_into('<H',gd,12,(free-1)&65535);struct.pack_into('<H',gd,44,(free-1)>>16)
    checksum=crc(seed,bytes(bitmap),4096)
    struct.pack_into('<H',gd,24,checksum&65535);struct.pack_into('<H',gd,56,checksum>>16)
    struct.pack_into('<H',gd,30,0);struct.pack_into('<H',gd,30,crc(crc(seed,bytes(4),4),bytes(gd),64)&65535)
    descriptors[:64]=gd
    free=struct.unpack_from('<I',clean,12)[0]|(struct.unpack_from('<I',clean,344)[0]<<32)
    struct.pack_into('<I',clean,12,(free-1)&0xffffffff);struct.pack_into('<I',clean,344,(free-1)>>32)
    struct.pack_into('<I',clean,1020,crc(0xffffffff,bytes(clean[:1020]),1020));primary[1024:2048]=clean
    count,maximum=struct.unpack_from('<HH',leaf,2);assert count<maximum
    offset=12+(count-1)*12;logical,length,hi,lo=struct.unpack_from('<IHHI',leaf,offset)
    assert logical+length==17 and length<32768
    if (hi<<32)+lo+length==block:struct.pack_into('<H',leaf,offset+4,length+1)
    else:
        struct.pack_into('<IHHI',leaf,12+count*12,17,1,block>>32,block&0xffffffff)
        struct.pack_into('<H',leaf,2,count+1)
    tail=12+12*maximum;struct.pack_into('<I',leaf,tail,crc(inode_seed,bytes(leaf[:tail]),tail))
    struct.pack_into('<I',raw,4,73728)
    sectors=struct.unpack_from('<I',raw,28)[0]|(struct.unpack_from('<H',raw,116)[0]<<32)
    struct.pack_into('<I',raw,28,(sectors+8)&0xffffffff);struct.pack_into('<H',raw,116,(sectors+8)>>32)
    raw[124:126]=bytes(2);raw[130:132]=bytes(2)
    checksum=crc(inode_seed,bytes(raw),256)
    struct.pack_into('<H',raw,124,checksum&65535);struct.pack_into('<H',raw,130,checksum>>16)
    inode_page=bytearray(inode_page);inode_page[inode_offset:inode_offset+256]=raw
    entries=[(0,bytes(primary)),(1,bytes(descriptors)),(bitmap_block,bytes(bitmap)),(inode_block,bytes(inode_page)),(leaf_block,bytes(leaf)),(block,b'Z'*4096)]
    patches=[(address*4096,list(data)) for address,data in entries]
    dirty=bytearray(primary);sb=bytearray(clean)
    struct.pack_into('<I',sb,96,struct.unpack_from('<I',sb,96)[0]|4)
    struct.pack_into('<I',sb,1020,crc(0xffffffff,bytes(sb[:1020]),1020));dirty[1024:2048]=sb
    # The append stages the data payload first, then the primary superblock and
    # inode, followed by extent, group descriptor and allocation bitmap pages.
    # Later orphan transactions reuse only the first slots in this journal.
    records=tx(13,[(block,b'Z'*4096),(0,bytes(dirty)),(inode_block,bytes(inode_page)),
                   (leaf_block,bytes(leaf)),(1,bytes(descriptors)),(bitmap_block,bytes(bitmap))],123456789,987654321)
    final=bytearray(header);struct.pack_into('>II',final,24,15,0);struct.pack_into('>I',final,88,9)
    struct.pack_into('>I',final,252,0);struct.pack_into('>I',final,252,crc(0xffffffff,bytes(final[:1024]),1024))
    patches.append((mapping[0]*4096,list(final)))
    patches.extend((mapping[i]*4096,list(record)) for i,record in enumerate(records,1))
    return patches
