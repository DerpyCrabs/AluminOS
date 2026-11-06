/* SPDX-License-Identifier: GPL-2.0-only */
#include "inode_adapter.h"
#include "inode_functions.h"
int aluminos_ext4_probe(const void *, size_t, uint64_t, uint64_t *);
static int context(const void *super, size_t length, uint64_t capacity,
                   struct ext4_super_block *es, struct super_block *sb,
                   struct ext4_sb_info *sbi, uint64_t *blocks) {
    int error = aluminos_ext4_probe(super,length,capacity,blocks);
    if (error) return error;
    __builtin_memcpy(es,super,1024);
    if (es->s_creator_os != EXT4_OS_LINUX) return -EOPNOTSUPP;
    *sbi = (struct ext4_sb_info){sb,es,ext4_chksum(~0U,es->s_uuid,16),64,256};
    sb->native=sbi;
    return 0;
}
int aluminos_ext4_group(const void *super, size_t slen, uint64_t capacity,
                       uint32_t group, const void *data, size_t len, uint64_t *table) {
    if (!data || !table || len!=64) return -EINVAL;
    struct ext4_super_block es; struct super_block sb; struct ext4_sb_info sbi;
    uint64_t blocks;
    int error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);
    if (error) return error;
    uint64_t groups=(blocks+es.s_blocks_per_group-1)/es.s_blocks_per_group;
    if (group>=groups) return -EINVAL;
    struct ext4_group_desc gd; __builtin_memcpy(&gd,data,64);
    if (gd.bg_checksum!=ext4_group_desc_csum(&sb,group,&gd)) return -EINVAL;
    uint64_t t=gd.bg_inode_table_lo|((uint64_t)gd.bg_inode_table_hi<<32);
    uint64_t b=gd.bg_block_bitmap_lo|((uint64_t)gd.bg_block_bitmap_hi<<32);
    uint64_t i=gd.bg_inode_bitmap_lo|((uint64_t)gd.bg_inode_bitmap_hi<<32);
    uint64_t count=es.s_inodes_per_group/16;
    if (!t || !b || !i || t>=blocks || b>=blocks || i>=blocks || count>blocks-t
        || b==i || (b>=t && b<t+count) || (i>=t && i<t+count)) return -EINVAL;
    *table=t;
    return 0;
}
int aluminos_ext4_inode(const void *super, size_t slen, uint64_t capacity,
                       uint32_t number, const void *data, size_t len) {
    if (!data || len!=256) return -EINVAL;
    struct ext4_super_block es; struct super_block sb; struct ext4_sb_info sbi;
    uint64_t blocks;
    int error=context(super,slen,capacity,&es,&sb,&sbi,&blocks);
    if (error) return error;
    if (!number || number>es.s_inodes_count) return -EINVAL;
    union { struct ext4_inode raw; unsigned char bytes[256]; } storage;
    __builtin_memcpy(storage.bytes,data,256);
    struct ext4_inode *raw=&storage.raw;
    if (raw->i_extra_isize>128 || raw->i_extra_isize%4) return -EINVAL;
    struct inode inode={&sb};
    struct ext4_inode_info ei={ext4_chksum(sbi.s_csum_seed,&number,4),raw->i_extra_isize};
    ei.i_csum_seed=ext4_chksum(ei.i_csum_seed,&raw->i_generation,4);
    return ext4_inode_csum_verify(&inode,raw,&ei) ? 0 : -EINVAL;
}
