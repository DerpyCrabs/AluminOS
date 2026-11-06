/* SPDX-License-Identifier: GPL-2.0-only */
#pragma once
#include "disk_adapter.h"
#include <stdbool.h>
#define le16_to_cpu(x) (x)
#define le32_to_cpu(x) (x)
#define EXT4_NAME_LEN 255
#define EXT4_DIR_ROUND 3
#define EXT4_MAX_REC_LEN 65535
#define EXT4_FT_DIR_CSUM 0xde
struct ext4_super_block {u32 s_inodes_count;};
struct ext4_sb_info {struct ext4_super_block *s_es;};
struct super_block {unsigned s_blocksize;struct ext4_sb_info *native;};
struct ext4_inode_info {u32 i_csum_seed;};
struct inode {struct super_block *i_sb;struct ext4_inode_info native;u32 flags;};
struct buffer_head {char *b_data;uint64_t b_blocknr;};
struct file;
#define EXT4_SB(sb) ((sb)->native)
#define EXT4_I(inode) (&(inode)->native)
#define EXT4_BLOCK_SIZE(sb) ((sb)->s_blocksize)
#define IS_CASEFOLDED(inode) (((inode)->flags&0x40000000)!=0)
#define IS_ENCRYPTED(inode) (((inode)->flags&0x800)!=0)
/* The caller admits only metadata_csum volumes before using this leaf API. */
#define ext4_has_feature_metadata_csum(sb) ((void)(sb),1)
#define EXT4_DIRENT_TAIL(block,size) ((struct ext4_dir_entry_tail *)((char *)(block)+(size)-sizeof(struct ext4_dir_entry_tail)))
#define unlikely(x) (x)
/* Diagnostics do not change Linux's error return. */
#define ext4_error_file(...) ((void)0)
#define ext4_error_inode(...) ((void)0)
#define warn_no_space_for_csum(inode) ((void)(inode))
