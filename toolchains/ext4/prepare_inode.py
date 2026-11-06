# SPDX-License-Identifier: GPL-2.0-only
"""Extract pinned upstream functions without rewriting checksum algorithms."""
def prepare(source,work):
    header=(source/'fs/ext4/ext4.h').read_text()
    text=header[:header.index('#ifndef')]
    for name in ('ext4_super_block','ext4_group_desc','ext4_inode'):
        start=header.index('struct '+name+'\n' if name=='ext4_group_desc' else 'struct '+name+' {')
        end=header.index('\n};',start)+3
        text+=header[start:end]+'\n'
    (work/'inode_structs.h').write_text(text)
    sup=(source/'fs/ext4/super.c').read_text()
    start=sup.index('static __le16 ext4_group_desc_csum(')
    end=sup.index('\n}\n',start)+3
    group=sup[start:end]
    start=group.index('\t/* old crc16 code */')
    end=group.index('\nout:',start)
    group=group[:start]+'\t/* Admission rejects non-metadata_csum volumes. */\n\t__builtin_trap();\n'+group[end:]
    inode=(source/'fs/ext4/inode.c').read_text()
    funcs=sup[:sup.index('#include')]+group+'\n'+inode[:inode.index('#include')]
    for name in ('static __u32 ext4_inode_csum(', 'static int ext4_inode_csum_verify(', 'void ext4_inode_csum_set('):
        start=inode.index(name); end=inode.index('\n}\n',start)+3
        funcs+=inode[start:end]+'\n'
    bitmap=(source/'fs/ext4/bitmap.c').read_text()
    start=bitmap.index('int ext4_inode_bitmap_csum_verify('); end=bitmap.index('\n}\n',start)+3
    funcs+=bitmap[:bitmap.index('#include')]+bitmap[start:end]+'\n'
    balloc=(source/'fs/ext4/balloc.c').read_text()
    funcs+=balloc[:balloc.index('#include')]
    for name in ('static inline int test_root(', 'int ext4_bg_has_super('):
        start=balloc.index(name); end=balloc.index('\n}\n',start)+3
        funcs+=balloc[start:end]+'\n'
    (work/'inode_functions.h').write_text(funcs)
