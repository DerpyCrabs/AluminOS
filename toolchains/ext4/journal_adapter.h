/* SPDX-License-Identifier: GPL-2.0-only */
#pragma once
#include "disk_adapter.h"
typedef uint32_t __be32;
typedef uint16_t __be16;
typedef uint64_t __be64, u64;
#define be16_to_cpu(x) __builtin_bswap16((uint16_t)(x))
#define JBD2_FLAG_SAME_UUID 2
#define JBD2_FLAG_LAST_TAG 8
#define JBD2_CHECKSUM_BYTES 8
#define be64_to_cpu(x) __builtin_bswap64((uint64_t)(x))
#define cpu_to_be16(x) __builtin_bswap16((uint16_t)(x))
#define cpu_to_be32(x) __builtin_bswap32((uint32_t)(x))
#define be32_to_cpu(x) __builtin_bswap32((uint32_t)(x))
#define EFSBADCRC 74
#define JBD2_MAGIC_NUMBER 0xc03b3998U
#define JBD2_SUPERBLOCK_V1 3
#define JBD2_SUPERBLOCK_V2 4
#define JBD2_MIN_JOURNAL_BLOCKS 1024
#define JBD2_KNOWN_ROCOMPAT_FEATURES 0
#define JBD2_KNOWN_INCOMPAT_FEATURES 0x3f
#define JBD2_CRC32C_CHKSUM 4
#define KERN_WARNING ""
#define KERN_ERR ""
#define printk(...) ((void)0)
#define jbd2_chksum ext4_chksum
#include "journal_structs.h"
typedef struct { journal_superblock_t *j_superblock; uint32_t j_blocksize,j_total_len,j_csum_seed; void *native; unsigned long j_first,j_last,j_head; u32 j_tail_sequence; u32 j_failed_commit; void *j_revoke,*j_revoke_table[2],*j_fs_dev; } journal_t;
static inline int jbd2_format_support_feature(journal_t *j) {return be32_to_cpu(j->j_superblock->s_header.h_blocktype)==4;}
static inline int jbd2_has_feature_fast_commit(journal_t *j) {return (be32_to_cpu(j->j_superblock->s_feature_incompat)&32)!=0;}
static inline int jbd2_has_feature_csum2(journal_t *j) {return (be32_to_cpu(j->j_superblock->s_feature_incompat)&8)!=0;}
static inline int jbd2_has_feature_csum3(journal_t *j) {return (be32_to_cpu(j->j_superblock->s_feature_incompat)&16)!=0;}
static inline int jbd2_has_feature_checksum(journal_t *j) {return (be32_to_cpu(j->j_superblock->s_feature_compat)&1)!=0;}
static inline int jbd2_journal_has_csum_v2or3(journal_t *j) {return jbd2_has_feature_csum2(j)||jbd2_has_feature_csum3(j);}
static inline int jbd2_journal_get_num_fc_blks(journal_superblock_t *s) {return be32_to_cpu(s->s_num_fc_blks);}

static inline int jbd2_has_feature_64bit(journal_t *j) {return (be32_to_cpu(j->j_superblock->s_feature_incompat)&2)!=0;}

static inline int jbd2_has_feature_async_commit(journal_t *j) {return (be32_to_cpu(j->j_superblock->s_feature_incompat)&4)!=0;}

#define JBD2_FLAG_ESCAPE 1
