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
struct inode {struct super_block *i_sb;struct ext4_inode_info native;u32 flags;u32 i_ino;uint16_t i_mode;};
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

#define cpu_to_le16(x) (x)
#define BUG_ON(x) do {if(x)__builtin_trap();} while(0)
#define EFSCORRUPTED EINVAL
#define ENOSPC 28
#define ENOENT 2
#define memcpy __builtin_memcpy
#define memset __builtin_memset
#define ext4_check_dir_entry(dir,file,de,bh,buf,size,offset) __ext4_check_dir_entry(__func__,__LINE__,dir,file,de,bh,buf,size,offset)
typedef uint16_t umode_t;
#define S_IFMT 0170000
#define S_IFREG 0100000
#define S_IFDIR 0040000
#define S_IFCHR 0020000
#define S_IFBLK 0060000
#define S_IFIFO 0010000
#define S_IFSOCK 0140000
#define S_IFLNK 0120000
#define EXT4_FT_UNKNOWN 0
#define EXT4_FT_REG_FILE 1
#define EXT4_FT_DIR 2
#define EXT4_FT_CHRDEV 3
#define EXT4_FT_BLKDEV 4
#define EXT4_FT_FIFO 5
#define EXT4_FT_SOCK 6
#define EXT4_FT_SYMLINK 7
/* Filetype and metadata checksums are required by volume admission. */
#define ext4_has_feature_filetype(sb) ((void)(sb),1)
struct dx_hash_info {u32 hash,minor_hash;};
struct ext4_filename {const unsigned char *name;unsigned length;struct dx_hash_info hinfo;};
#define fname_len(f) ((f)->length)
#define fname_name(f) ((f)->name)
#define EXT4_DIRENT_HASHES(de) ((struct ext4_dir_entry_hash *)((char *)(de)+((8+(de)->name_len+3)&~3)))
