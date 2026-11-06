/* SPDX-License-Identifier: GPL-2.0-only */
#pragma once
#include "disk_adapter.h"
#define EXT4_N_BLOCKS 15
#define EXT4_GOOD_OLD_INODE_SIZE 128
#define EXT4_OS_LINUX 0
#define i_checksum_lo osd2.linux2.l_i_checksum_lo
#define cpu_to_le16(x) (x)
#define le16_to_cpu(x) (x)
#include "inode_structs.h"
struct super_block;
struct ext4_sb_info {
    struct super_block *s_sb;
    struct ext4_super_block *s_es;
    uint32_t s_csum_seed;
    uint16_t s_desc_size, s_inode_size;
};
struct super_block { struct ext4_sb_info *native; };
struct inode { struct super_block *i_sb; uint64_t i_blocks; unsigned i_blkbits; uint32_t native_flags;unsigned i_nlink; };
struct ext4_inode_info { uint32_t i_csum_seed,i_dtime; unsigned i_extra_isize; struct inode vfs_inode; };
#define EXT4_SB(sb) ((sb)->native)
#define EXT4_INODE_SIZE(sb) (EXT4_SB(sb)->s_inode_size)
#define EXT4_FITS_IN_INODE(raw, ei, field) (offsetof(struct ext4_inode, field) + sizeof((raw)->field) <= 128 + (ei)->i_extra_isize)
static inline int ext4_has_feature_metadata_csum(struct super_block *sb) {
    return (EXT4_SB(sb)->s_es->s_feature_ro_compat & 0x400) != 0;
}
struct buffer_head { const unsigned char *b_data; };
#define EXT4_INODES_PER_GROUP(sb) (EXT4_SB(sb)->s_es->s_inodes_per_group)
#define EXT4_BG_INODE_BITMAP_CSUM_HI_END (offsetof(struct ext4_group_desc,bg_inode_bitmap_csum_hi)+2)
typedef uint32_t ext4_group_t;
#define le32_to_cpu(x) (x)
static inline int ext4_has_feature_sparse_super2(struct super_block *sb) { return (EXT4_SB(sb)->s_es->s_feature_compat&0x200)!=0; }
static inline int ext4_has_feature_sparse_super(struct super_block *sb) { return (EXT4_SB(sb)->s_es->s_feature_ro_compat&1)!=0; }

typedef uint64_t ext4_fsblk_t;
#define EXT4_DESC_SIZE(sb) (EXT4_SB(sb)->s_desc_size)
#define EXT4_MIN_DESC_SIZE_64BIT 64
#define EXT4_CLUSTERS_PER_GROUP(sb) (EXT4_SB(sb)->s_es->s_clusters_per_group)
#define EXT4_BG_BLOCK_BITMAP_CSUM_HI_END (offsetof(struct ext4_group_desc,bg_block_bitmap_csum_hi)+2)
static inline int ext4_has_group_desc_csum(struct super_block *sb) {return ext4_has_feature_metadata_csum(sb);}
/* Private, exclusively owned staging buffers; these are non-atomic bit ops. */
static inline void mb_set_bit(unsigned bit,void *p) {((unsigned char *)p)[bit/8]|=1U<<(bit%8);}
static inline void mb_clear_bit(unsigned bit,void *p) {((unsigned char *)p)[bit/8]&=~(1U<<(bit%8));}

typedef uint64_t u64;
typedef int64_t loff_t;
#define READ_ONCE(x) (x)
#define WRITE_ONCE(x,v) ((x)=(v))
#define i_blocks_high osd2.linux2.l_i_blocks_high
#define EFSCORRUPTED EINVAL
#define EXT4_INODE_HUGE_FILE 18
static inline void ext4_clear_inode_flag(struct inode *inode,unsigned bit) {inode->native_flags&=~(1U<<bit);}
static inline void ext4_set_inode_flag(struct inode *inode,unsigned bit) {inode->native_flags|=1U<<bit;}
static inline int ext4_has_feature_huge_file(struct super_block *sb) {return (EXT4_SB(sb)->s_es->s_feature_ro_compat&8)!=0;}

typedef uint64_t blkcnt_t;
struct timespec64 {int64_t tv_sec;long tv_nsec;};
#define unlikely(x) (x)
static inline int ext4_test_inode_flag(struct inode *inode,unsigned bit){return (inode->native_flags&(1U<<bit))!=0;}
